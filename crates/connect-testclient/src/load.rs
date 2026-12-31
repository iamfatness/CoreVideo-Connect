//! Load generation for the capacity measurement (`connect-load`, plan Task 11 step 3; spec 5
//! "Slots").
//!
//! A [`LoadClient`] is a light panel: WebSocket control (`ws://` or `wss://`), one str0m peer on
//! one thread, and nothing decoded. A talker latches its first talk channel and sends a fixed loop
//! of real Opus frames (uplink settings: mono VOIP 32 kbit/s, 10 ms, FEC on, DTX off) every 10 ms,
//! so the node decodes, mixes and encodes exactly as for a person speaking; a listener only counts
//! the packets of its personal mix. One client in ten talks.
//!
//! Joins come from guest links through the Worker ([`Joins::Guest`], production) or from tokens
//! signed with the committed test key ([`Joins::TestKey`], a local node that trusts it, such as
//! `cargo run -p connect-server --example load-node`). [`load_show`] is the show both ends assume
//! for test-key joins; `connect-load setup` creates the same shape in a Worker.
//!
//! The verdict comes from the node's own counters (`GET /internal/stats`, the node secret): tick
//! overruns over ticks run, per step.

use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use connect_proto::{
    Assign, Channel, ChannelId, ClientMsg, DEFAULT_DUCK_DB, KeyAction, MemberConfig, MemberKind,
    PROTOCOL_VERSION, ServerMsg, ShowConfig,
};
use futures_util::SinkExt;
use futures_util::stream::{SplitSink, StreamExt};
use str0m::change::SdpAnswer;
use str0m::format::Codec;
use str0m::media::{Direction, Frequency, MediaKind, MediaTime, Mid, Pt};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};
use url::Url;

use crate::{FRAME, RATE, UP_BITRATE, UP_LOSS_PERC, sign_test_token, test_claims};

/// Organisation of the load-test shows.
pub const LOAD_ORG: &str = "o_connectloadtest0";
/// Members per load show (the per-show limit).
pub const MEMBERS_PER_SHOW: usize = 100;
/// One client in this many talks.
pub const TALKER_EVERY: usize = 10;
/// The channel everyone in a load show talks and listens on.
pub const LOAD_CHANNEL: ChannelId = 1;

const B32: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

fn b32(mut n: u64, len: usize) -> String {
    let mut out = vec![b'a'; len];
    for c in out.iter_mut().rev() {
        *c = B32[(n % 32) as usize];
        n /= 32;
    }
    String::from_utf8(out).expect("ascii")
}

/// Show id of load show `i` (`s_` + 16, the Worker's SHOW_ID).
pub fn load_show_id(i: usize) -> String {
    format!("s_connectload{:05}", i)
}

/// Member `m` of load show `i` (`mb_` + 16 base32, the Worker's MEMBER_ID).
pub fn load_member_id(i: usize, m: usize) -> String {
    format!("mb_load{}", b32((i * MEMBERS_PER_SHOW + m) as u64, 12))
}

/// Load show `i`: one channel, [`MEMBERS_PER_SHOW`] guest-link members who all talk and listen
/// on it (the mixer bench's shape: every listener hears every talker).
pub fn load_show(i: usize) -> ShowConfig {
    ShowConfig {
        show: load_show_id(i),
        org: LOAD_ORG.into(),
        name: format!("Load test {i}"),
        version: 1,
        channels: vec![Channel {
            id: LOAD_CHANNEL,
            name: "Load".into(),
            color: "#336699".into(),
        }],
        members: (0..MEMBERS_PER_SHOW)
            .map(|m| MemberConfig {
                id: load_member_id(i, m),
                kind: MemberKind::GuestLink,
                person: None,
                name: format!("Load {i}.{m}"),
                assigns: vec![Assign {
                    channel: LOAD_CHANNEL,
                    talk: true,
                    listen: true,
                    level_db: 0.0,
                    pan: 0.0,
                }],
                role: None,
                feeds: vec![],
                ifb_talk: vec![],
                controller: false,
                all_talk: false,
                tally_pin: None,
            })
            .collect(),
        feeds: vec![],
        ifbs: vec![],
        ifb_duck_db: DEFAULT_DUCK_DB,
        slug: None,
    }
}

/// Where client `k` joins: shows fill in order, [`MEMBERS_PER_SHOW`] each.
pub fn slot(k: usize) -> (usize, usize) {
    (k / MEMBERS_PER_SHOW, k % MEMBERS_PER_SHOW)
}

/// Whether client `k` talks.
pub fn is_talker(k: usize) -> bool {
    k % TALKER_EVERY == TALKER_EVERY - 1
}

/// One guest link per load member (`connect-load setup` writes these).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct GuestCode {
    pub show: String,
    pub member: String,
    pub code: String,
    pub link: String,
}

/// How clients get join tokens.
pub enum Joins {
    /// `POST {worker}/api/guest {code, name}` with code `k` for client `k`.
    Guest {
        worker: Url,
        codes: Vec<GuestCode>,
        http: reqwest::Client,
    },
    /// Tokens signed with the committed test key for [`load_show`] members, all on `node`.
    TestKey { node: Url },
}

/// The node's WebSocket URL from a Worker `node` answer (`https://host` -> `wss://host/ws`): the
/// one rule web `socketUrl` and connect-core follow (`connect_proto::node_socket_url`).
pub fn ws_url(node: &str) -> Result<Url> {
    connect_proto::node_socket_url(node).with_context(|| {
        format!("node URL {node}: want https://, wss://, or http:// / ws:// on loopback")
    })
}

/// The node's `/internal/stats` URL from its WebSocket URL.
pub fn stats_url(ws: &Url) -> Result<Url> {
    let mut u = ws.clone();
    let scheme = if u.scheme() == "wss" { "https" } else { "http" };
    u.set_scheme(scheme).ok().context("scheme")?;
    u.set_path("/internal/stats");
    Ok(u)
}

impl Joins {
    /// A fresh join for client `k`: the node's WebSocket URL and a join token.
    pub async fn join(&self, k: usize) -> Result<(Url, String)> {
        match self {
            Joins::TestKey { node } => {
                let (show, m) = slot(k);
                let token = sign_test_token(test_claims(
                    &load_member_id(show, m),
                    &load_show_id(show),
                    LOAD_ORG,
                ));
                Ok((node.clone(), token))
            }
            Joins::Guest {
                worker,
                codes,
                http,
            } => {
                if codes.is_empty() {
                    bail!("no guest codes");
                }
                let code = &codes[k % codes.len()];
                let url = worker.join("api/guest")?;
                let body = serde_json::json!({ "code": code.code, "name": format!("Load {k}") });
                let deadline = Instant::now() + Duration::from_secs(600);
                loop {
                    let res = http
                        .post(url.clone())
                        .header("content-type", "application/json")
                        .body(body.to_string())
                        .send()
                        .await
                        .context("POST /api/guest")?;
                    let status = res.status().as_u16();
                    let v: serde_json::Value = res.json().await.unwrap_or_default();
                    match status {
                        200 => {
                            let node = v["node"].as_str().context("join answer has no node")?;
                            let token = v["token"].as_str().context("join answer has no token")?;
                            return Ok((ws_url(node)?, token.to_owned()));
                        }
                        202 | 429 if Instant::now() < deadline => {
                            let wait = v["retry_after_s"].as_u64().unwrap_or(15).clamp(1, 60);
                            tokio::time::sleep(Duration::from_secs(wait)).await;
                        }
                        _ => bail!("guest join for {} refused: {status} {v}", code.member),
                    }
                }
            }
        }
    }
}

/// The node's counters (`GET /internal/stats`).
#[derive(Clone, Copy, Debug, Default)]
pub struct NodeStats {
    pub ticks: u64,
    pub overruns: u64,
    pub sessions: u64,
    /// Opus encodes run (0 from a node that does not report them).
    pub encodes: u64,
}

/// Reads `GET /internal/stats` with the node secret.
pub async fn node_stats(http: &reqwest::Client, url: &Url, secret: &str) -> Result<NodeStats> {
    let res = http
        .get(url.clone())
        .bearer_auth(secret)
        .send()
        .await
        .context("GET /internal/stats")?;
    let status = res.status();
    if !status.is_success() {
        bail!("/internal/stats answered {status}");
    }
    let v: serde_json::Value = res.json().await.context("stats JSON")?;
    let n = |k: &str| {
        v[k].as_u64()
            .with_context(|| format!("stats has no {k}: {v}"))
    };
    Ok(NodeStats {
        ticks: n("ticks")?,
        overruns: n("overruns")?,
        sessions: n("sessions")?,
        encodes: v["encodes"].as_u64().unwrap_or(0),
    })
}

/// A TLS client config for `wss://` nodes (webpki roots, aws-lc-rs: str0m's crypto library too).
pub fn tls_config() -> Result<Arc<rustls::ClientConfig>> {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .context("TLS versions")?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Ok(Arc::new(cfg))
}

/// The talker's loop of uplink frames: 1 s of a speech-like signal (voiced harmonics under a
/// syllable-rate envelope, plus breath noise), Opus-encoded once.
fn talk_frames() -> &'static [Vec<u8>] {
    static FRAMES: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
    FRAMES.get_or_init(|| {
        let mut enc = opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::Voip)
            .expect("Opus encoder");
        enc.set_bitrate(opus::Bitrate::Bits(UP_BITRATE))
            .expect("bitrate");
        enc.set_inband_fec(true).expect("fec");
        enc.set_packet_loss_perc(UP_LOSS_PERC).expect("loss perc");
        enc.set_dtx(false).expect("dtx");
        let mut rng: u64 = 0x2545_F491_4F6C_DD1D;
        let mut pkt = [0u8; 1500];
        let mut pcm = [0f32; FRAME];
        (0..100)
            .map(|f| {
                for (i, s) in pcm.iter_mut().enumerate() {
                    let t = (f * FRAME + i) as f32 / RATE as f32;
                    let env = 0.5 + 0.5 * (std::f32::consts::TAU * 4.0 * t).sin();
                    let f0 = 140.0 + 30.0 * (std::f32::consts::TAU * 0.7 * t).sin();
                    let voiced: f32 = (1..=6)
                        .map(|h| (std::f32::consts::TAU * f0 * h as f32 * t).sin() / h as f32)
                        .sum();
                    rng ^= rng << 13;
                    rng ^= rng >> 7;
                    rng ^= rng << 17;
                    let noise = (rng >> 40) as f32 / (1u64 << 24) as f32 - 0.5;
                    *s = 0.15 * env * voiced + 0.02 * noise;
                }
                let n = enc.encode_float(&pcm, &mut pkt).expect("encode");
                pkt[..n].to_vec()
            })
            .collect()
    })
}

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    connected: AtomicBool,
    /// The WebSocket or the media connection ended.
    closed: AtomicBool,
    /// Personal-mix packets received.
    rx: AtomicU64,
    /// Uplink packets sent.
    tx: AtomicU64,
}

/// One joined, media-connected load client. Dropping it leaves the show.
pub struct LoadClient {
    shared: Arc<Shared>,
    _sink: tokio::sync::Mutex<SplitSink<WsStream, Message>>,
    reader: tokio::task::JoinHandle<()>,
    net: Option<std::thread::JoinHandle<()>>,
    talker: bool,
}

/// How long a join waits for `Welcome` and then for media.
const JOIN_WAIT: Duration = Duration::from_secs(15);

/// The local address the OS would use to reach `ip`.
fn local_ip_towards(ip: IpAddr) -> Result<IpAddr> {
    if ip.is_loopback() {
        return Ok(ip);
    }
    let any: IpAddr = if ip.is_ipv4() {
        [0, 0, 0, 0].into()
    } else {
        std::net::Ipv6Addr::UNSPECIFIED.into()
    };
    let s = UdpSocket::bind(SocketAddr::new(any, 0))?;
    s.connect(SocketAddr::new(ip, 9))?;
    Ok(s.local_addr()?.ip())
}

impl LoadClient {
    /// Joins at `ws` with `token`; a talker latches its first talk channel once media is up.
    /// `listen_db` sets the listen level on [`LOAD_CHANNEL`] (a level no other client uses gives
    /// this client a mix of its own: the worst case for the node's shared encoders).
    pub async fn join(
        ws: &Url,
        token: &str,
        talker: bool,
        listen_db: Option<f32>,
        tls: &Arc<rustls::ClientConfig>,
    ) -> Result<LoadClient> {
        str0m::crypto::from_feature_flags().install_process_default();
        let host = ws.host_str().context("node URL has no host")?;
        let port = ws.port_or_known_default().context("node URL port")?;
        let node_ip = tokio::net::lookup_host((host.trim_matches(['[', ']']), port))
            .await
            .with_context(|| format!("resolve {host}"))?
            .map(|a| a.ip())
            .find(|ip| ip.is_ipv4())
            .context("node has no IPv4 address")?;
        let (mut stream, _) = tokio_tungstenite::connect_async_tls_with_config(
            ws.as_str(),
            None,
            false,
            Some(Connector::Rustls(tls.clone())),
        )
        .await
        .with_context(|| format!("WebSocket connect to {ws}"))?;

        let ip = local_ip_towards(node_ip)?;
        let bind: IpAddr = if ip.is_loopback() {
            ip
        } else {
            [0, 0, 0, 0].into()
        };
        let socket = UdpSocket::bind(SocketAddr::new(bind, 0)).context("bind media socket")?;
        let local = SocketAddr::new(ip, socket.local_addr()?.port());
        let mut rtc = Rtc::builder()
            .set_reordering_size_audio(0)
            .build(Instant::now());
        rtc.add_local_candidate(Candidate::host(local, "udp").context("host candidate")?);
        let mut api = rtc.sdp_api();
        let mid = api.add_media(MediaKind::Audio, Direction::SendRecv, None, None, None);
        let (offer, pending) = api.apply().context("SDP offer")?;
        let hello = ClientMsg::Hello {
            v: PROTOCOL_VERSION,
            token: token.into(),
            sdp_offer: offer.to_sdp_string(),
        };
        stream
            .send(Message::Text(serde_json::to_string(&hello)?.into()))
            .await
            .context("send Hello")?;
        let (sdp_answer, talk_channel) = loop {
            let m = tokio::time::timeout(JOIN_WAIT, stream.next())
                .await
                .context("no answer to Hello")?;
            match m {
                Some(Ok(Message::Text(t))) => match serde_json::from_str::<ServerMsg>(&t)? {
                    ServerMsg::Welcome {
                        sdp_answer, show, ..
                    } => {
                        let ch = show.channels.iter().find(|c| c.talk).map(|c| c.channel.id);
                        break (sdp_answer, ch);
                    }
                    ServerMsg::Error { code, message } => {
                        bail!("join refused: {code:?} {message}")
                    }
                    _ => continue,
                },
                Some(Ok(Message::Close(_))) | None => bail!("closed before Welcome"),
                Some(Ok(_)) => continue,
                Some(Err(e)) => bail!("WebSocket: {e}"),
            }
        };
        rtc.sdp_api()
            .accept_answer(pending, SdpAnswer::from_sdp_string(&sdp_answer)?)
            .context("accept SDP answer")?;

        let shared = Arc::new(Shared::default());
        let (mut sink, mut source) = stream.split();
        let reader = {
            let shared = shared.clone();
            tokio::spawn(async move {
                // Read the whole time (the node drops a client that stops reading).
                while let Some(m) = source.next().await {
                    if matches!(m, Ok(Message::Close(_)) | Err(_)) {
                        break;
                    }
                }
                shared.closed.store(true, Ordering::SeqCst);
            })
        };
        let net = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("load-net".into())
                .spawn(move || net_loop(rtc, socket, local, mid, talker, shared))?
        };
        let deadline = Instant::now() + JOIN_WAIT;
        while !shared.connected.load(Ordering::SeqCst) {
            if Instant::now() > deadline || shared.closed.load(Ordering::SeqCst) {
                shared.stop.store(true, Ordering::SeqCst);
                bail!("media did not connect within {JOIN_WAIT:?}");
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        if talker {
            let channel = talk_channel.context("talker has no talk channel")?;
            let key = ClientMsg::Key {
                channel,
                action: KeyAction::Latch,
            };
            sink.send(Message::Text(serde_json::to_string(&key)?.into()))
                .await
                .context("send Key")?;
        }
        if let Some(level_db) = listen_db {
            let listen = ClientMsg::Listen {
                channel: LOAD_CHANNEL,
                on: true,
                level_db,
            };
            sink.send(Message::Text(serde_json::to_string(&listen)?.into()))
                .await
                .context("send Listen")?;
        }
        Ok(LoadClient {
            shared,
            _sink: tokio::sync::Mutex::new(sink),
            reader,
            net: Some(net),
            talker,
        })
    }

    /// Whether the node closed the WebSocket or the media connection ended.
    pub fn closed(&self) -> bool {
        self.shared.closed.load(Ordering::SeqCst)
    }

    pub fn talker(&self) -> bool {
        self.talker
    }

    /// Packets received (personal mix) and sent (uplink) so far.
    pub fn counts(&self) -> (u64, u64) {
        (
            self.shared.rx.load(Ordering::Relaxed),
            self.shared.tx.load(Ordering::Relaxed),
        )
    }
}

impl Drop for LoadClient {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.reader.abort();
        if let Some(t) = self.net.take() {
            let _ = t.join();
        }
    }
}

fn net_loop(
    mut rtc: Rtc,
    socket: UdpSocket,
    local: SocketAddr,
    offered: Mid,
    talker: bool,
    shared: Arc<Shared>,
) {
    let frames = talk_frames();
    let mut buf = vec![0u8; 2048];
    let mut mid = offered;
    let mut pt: Option<Pt> = None;
    let mut k: u64 = 0;
    let mut next_send = Instant::now();
    'run: while !shared.stop.load(Ordering::SeqCst) {
        let now = Instant::now();
        if talker && shared.connected.load(Ordering::Relaxed) && now >= next_send {
            if let Some(w) = rtc.writer(mid) {
                if pt.is_none() {
                    pt = w
                        .payload_params()
                        .find(|p| p.spec().codec == Codec::Opus)
                        .map(|p| p.pt());
                }
                if let Some(p) = pt {
                    let t = MediaTime::new(k * FRAME as u64, Frequency::FORTY_EIGHT_KHZ);
                    let data = frames[(k % frames.len() as u64) as usize].clone();
                    if w.write(p, now, t, data).is_ok() {
                        shared.tx.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            k += 1;
            next_send += Duration::from_millis(10);
            if next_send + Duration::from_millis(50) < now {
                next_send = now + Duration::from_millis(10);
            }
        }
        let timeout = loop {
            match rtc.poll_output() {
                Ok(Output::Timeout(t)) => break t,
                Ok(Output::Transmit(t)) => {
                    let _ = socket.send_to(&t.contents, t.destination);
                }
                Ok(Output::Event(e)) => match e {
                    Event::Connected => shared.connected.store(true, Ordering::SeqCst),
                    Event::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                        break 'run;
                    }
                    Event::MediaAdded(m) if m.kind == MediaKind::Audio => mid = m.mid,
                    Event::MediaData(d) if !d.data.is_empty() => {
                        shared.rx.fetch_add(1, Ordering::Relaxed);
                    }
                    _ => {}
                },
                Err(_) => break 'run,
            }
        };
        let now = Instant::now();
        let mut until = timeout.min(now + Duration::from_millis(50));
        if talker && shared.connected.load(Ordering::Relaxed) {
            until = until.min(next_send);
        }
        let wait = until.saturating_duration_since(now);
        if wait.is_zero() {
            let _ = rtc.handle_input(Input::Timeout(now));
            continue;
        }
        let _ = socket.set_read_timeout(Some(wait.max(Duration::from_millis(1))));
        match socket.recv_from(&mut buf) {
            Ok((n, source)) => {
                if let Ok(contents) = buf[..n].try_into() {
                    let _ = rtc.handle_input(Input::Receive(
                        Instant::now(),
                        Receive {
                            proto: Protocol::Udp,
                            source,
                            destination: local,
                            contents,
                        },
                    ));
                }
            }
            Err(_) => {
                let _ = rtc.handle_input(Input::Timeout(Instant::now()));
            }
        }
    }
    shared.connected.store(false, Ordering::SeqCst);
    shared.closed.store(true, Ordering::SeqCst);
}

/// What one step of the measurement saw.
#[derive(Clone, Debug)]
pub struct Step {
    pub clients: usize,
    pub talkers: usize,
    pub ticks: u64,
    pub overruns: u64,
    /// Clients that were dropped (or dropped out) during the step.
    pub lost: usize,
    /// Lowest personal-mix packet rate any listener saw, per second (100 when nothing is lost).
    pub min_rx_pps: f64,
    pub node_sessions: u64,
    /// Opus encodes per tick (one per distinct mix).
    pub encodes_per_tick: f64,
}

impl Step {
    /// Overruns at or under `limit` and no client lost.
    pub fn passes(&self, limit: f64) -> bool {
        self.overrun_ratio() <= limit && self.lost == 0
    }

    pub fn overrun_ratio(&self) -> f64 {
        if self.ticks == 0 {
            0.0
        } else {
            self.overruns as f64 / self.ticks as f64
        }
    }
}

/// The capacity limit (spec 5): tick overruns at or under 0.1% of ticks.
pub const OVERRUN_LIMIT: f64 = 0.001;

/// Measurement settings.
pub struct Plan {
    pub step: usize,
    pub max: usize,
    pub settle: Duration,
    pub window: Duration,
    /// Overrun ratio a step may reach and pass ([`OVERRUN_LIMIT`] for the capacity verdict).
    pub limit: f64,
    /// Every client listens at its own level ([`distinct_level`]): one mix, so one encode, per
    /// client. Off: the load shape's listeners all share one mix.
    pub distinct: bool,
}

/// Client `k`'s listen level when every client gets its own mix: 0.0, -0.1, ... -59.9 dB.
pub fn distinct_level(k: usize) -> f32 {
    -((k % 600) as f32) / 10.0
}

/// Steps the client count by `plan.step` until overruns pass `plan.limit` over a window,
/// a client is lost, or `plan.max` is reached. `on_step` sees each step as it finishes. Returns
/// every step; the capacity is the last passing step's client count.
pub async fn measure(
    joins: &Joins,
    stats: &Url,
    secret: &str,
    plan: &Plan,
    mut on_step: impl FnMut(&Step),
) -> Result<Vec<Step>> {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()?;
    let tls = tls_config()?;
    let mut clients: Vec<LoadClient> = Vec::new();
    let mut steps = Vec::new();
    let mut target = 0;
    while target < plan.max {
        target = (target + plan.step).min(plan.max);
        while clients.len() < target {
            let k = clients.len();
            let (ws, token) = joins.join(k).await?;
            if ws.host_str() != stats.host_str()
                || ws.port_or_known_default() != stats.port_or_known_default()
            {
                bail!("client {k} was placed on {ws}, not on the node being measured ({stats})");
            }
            let level = plan.distinct.then(|| distinct_level(k));
            let c = LoadClient::join(&ws, &token, is_talker(k), level, &tls)
                .await
                .with_context(|| format!("client {k}"))?;
            clients.push(c);
        }
        tokio::time::sleep(plan.settle).await;
        let s0 = node_stats(&http, stats, secret).await?;
        let rx0: Vec<u64> = clients.iter().map(|c| c.counts().0).collect();
        let t0 = Instant::now();
        let lost0 = clients.iter().filter(|c| c.closed()).count();
        tokio::time::sleep(plan.window).await;
        let s1 = node_stats(&http, stats, secret).await?;
        let secs = t0.elapsed().as_secs_f64();
        let min_rx_pps = clients
            .iter()
            .zip(&rx0)
            .filter(|(c, _)| !c.talker())
            .map(|(c, r0)| (c.counts().0 - r0) as f64 / secs)
            .fold(f64::INFINITY, f64::min);
        let step = Step {
            clients: clients.len(),
            talkers: clients.iter().filter(|c| c.talker()).count(),
            ticks: s1.ticks - s0.ticks,
            overruns: s1.overruns - s0.overruns,
            lost: clients.iter().filter(|c| c.closed()).count().max(lost0),
            min_rx_pps: if min_rx_pps.is_finite() {
                min_rx_pps
            } else {
                0.0
            },
            node_sessions: s1.sessions,
            encodes_per_tick: if s1.ticks > s0.ticks {
                (s1.encodes - s0.encodes) as f64 / (s1.ticks - s0.ticks) as f64
            } else {
                0.0
            },
        };
        on_step(&step);
        let done = !step.passes(plan.limit);
        steps.push(step);
        if done {
            break;
        }
    }
    Ok(steps)
}

/// The capacity the steps show: the largest client count whose step passed `limit`, if any.
pub fn capacity(steps: &[Step], limit: f64) -> Option<usize> {
    steps
        .iter()
        .filter(|s| s.passes(limit))
        .map(|s| s.clients)
        .max()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_match_the_worker_formats() {
        let show = |s: &str| {
            s.len() == 18
                && s.starts_with("s_")
                && s[2..]
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        };
        let member = |s: &str| {
            s.len() == 19 && s.starts_with("mb_") && s[3..].bytes().all(|b| B32.contains(&b))
        };
        assert!(LOAD_ORG.len() == 18 && LOAD_ORG.starts_with("o_"));
        for i in [0, 1, 99, 12345] {
            assert!(show(&load_show_id(i)), "{}", load_show_id(i));
            for m in [0, 1, 99] {
                assert!(member(&load_member_id(i, m)), "{}", load_member_id(i, m));
            }
        }
        assert_ne!(load_member_id(0, 1), load_member_id(1, 1));
        let cfg = load_show(3);
        assert!(connect_proto::validate(&cfg).is_ok());
        assert_eq!(cfg.members.len(), MEMBERS_PER_SHOW);
    }

    #[test]
    fn urls() {
        let ws = ws_url("https://n-abcdefghijklmnop.connect.corevideo.io").unwrap();
        assert_eq!(
            ws.as_str(),
            "wss://n-abcdefghijklmnop.connect.corevideo.io/ws"
        );
        assert_eq!(
            stats_url(&ws).unwrap().as_str(),
            "https://n-abcdefghijklmnop.connect.corevideo.io/internal/stats"
        );
        let local = ws_url("http://127.0.0.1:18080").unwrap();
        assert_eq!(local.as_str(), "ws://127.0.0.1:18080/ws");
        assert_eq!(
            stats_url(&local).unwrap().as_str(),
            "http://127.0.0.1:18080/internal/stats"
        );
        assert!(ws_url("ftp://x").is_err());
        assert!(
            ws_url("http://n.example").is_err(),
            "plain http off loopback"
        );
    }

    #[test]
    fn one_in_ten_talks_and_shows_fill_in_order() {
        assert_eq!((0..100).filter(|k| is_talker(*k)).count(), 10);
        assert_eq!(slot(0), (0, 0));
        assert_eq!(slot(99), (0, 99));
        assert_eq!(slot(100), (1, 0));
    }

    #[test]
    fn talk_frames_are_opus() {
        let f = talk_frames();
        assert_eq!(f.len(), 100);
        assert!(f.iter().all(|p| p.len() > 10 && p.len() < 200));
    }
}
