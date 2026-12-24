//! Shared helpers for the in-process server tests: fixture-signed join tokens, a raw WebSocket
//! client, and a str0m peer that offers audio and can send RTP.

#![allow(dead_code)]

use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use connect_auth::{CONNECT_ISS, Jwks, Verifier};
use connect_proto::{
    Assign, Channel, ChannelId, ClientMsg, Feed, FeedAssign, FeedId, Ifb, IfbId, MemberConfig,
    MemberKind, PROTOCOL_VERSION, ServerMsg, SessionId, ShowConfig, ShowView,
};
use connect_server::tally::{StaticTallySource, TallySource};
use connect_server::{ServerConfig, ShowSource, Started, StaticShowSource};
use futures_util::{SinkExt, StreamExt};
use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use str0m::change::{SdpAnswer, SdpPendingOffer};
use str0m::format::Codec;
use str0m::media::{Direction, MediaKind, Mid};
use str0m::net::{Protocol, Receive};
use str0m::rtp::{RtpWrite, SeqNo};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tokio_util::sync::CancellationToken;

pub const SHOW: &str = "s_show1";
pub const ORG: &str = "o_org1";
pub const ALICE: &str = "mb_alice";
pub const BOB: &str = "mb_bob";
pub const CAROL: &str = "mb_carol";
pub const NODE_SECRET: &str = "node-secret-for-tests";

pub fn assign(channel: ChannelId, talk: bool, listen: bool) -> Assign {
    Assign {
        channel,
        talk,
        listen,
        level_db: 0.0,
        pan: 0.0,
    }
}

pub fn member(id: &str, name: &str, assigns: Vec<Assign>) -> MemberConfig {
    MemberConfig {
        id: id.into(),
        kind: MemberKind::Person,
        person: Some(format!("p_{id}")),
        name: name.into(),
        assigns,
        role: None,
        feeds: vec![],
        ifb_talk: vec![],
        controller: false,
        all_talk: false,
        tally_pin: None,
    }
}

/// Channels 1..=3. Alice talks and listens on 1 and 2; Bob listens on 1 and talks on 2; Carol
/// listens on 3 only.
pub fn show_config(version: u64) -> ShowConfig {
    show_config_for(SHOW, version)
}

/// [`show_config`] under another show id.
pub fn show_config_for(show: &str, version: u64) -> ShowConfig {
    ShowConfig {
        show: show.into(),
        org: ORG.into(),
        name: "Test show".into(),
        version,
        channels: (1..=3)
            .map(|id| Channel {
                id,
                name: format!("Ch {id}"),
                color: "#336699".into(),
            })
            .collect(),
        members: vec![
            member(
                ALICE,
                "Alice",
                vec![assign(1, true, true), assign(2, true, true)],
            ),
            member(
                BOB,
                "Bob",
                vec![assign(1, false, true), assign(2, true, false)],
            ),
            member(CAROL, "Carol", vec![assign(3, false, true)]),
        ],
        feeds: vec![],
        ifbs: vec![],
        ifb_duck_db: connect_proto::DEFAULT_DUCK_DB,
        slug: Some("test-show".into()),
    }
}

pub const TALENT: &str = "mb_talent";
pub const PUB: &str = "mb_pub";

/// Protocol v2 show for the feed, IFB and pro-key tests. Channels 1..=3.
///
/// - Alice: talk + listen 1 and 2; controller; all-talk; keys IFB 1.
/// - Bob: talk + listen 1, listen 2; listens to feed 1.
/// - Carol: listen 3 only; no feed, no IFB.
/// - Talent: listen 1; listens to feed 1; IFB 1's talent.
/// - Pub: listen 1; publishes feed 1.
pub fn pro_config(version: u64) -> ShowConfig {
    let mut alice = member(
        ALICE,
        "Alice",
        vec![assign(1, true, true), assign(2, true, true)],
    );
    alice.controller = true;
    alice.all_talk = true;
    alice.ifb_talk = vec![1];
    let mut bob = member(
        BOB,
        "Bob",
        vec![assign(1, true, true), assign(2, false, true)],
    );
    bob.feeds = vec![feed_assign(1)];
    let carol = member(CAROL, "Carol", vec![assign(3, false, true)]);
    let mut talent = member(TALENT, "Talent", vec![assign(1, false, true)]);
    talent.feeds = vec![feed_assign(1)];
    let publisher = member(PUB, "Pub", vec![assign(1, false, true)]);
    ShowConfig {
        show: SHOW.into(),
        org: ORG.into(),
        name: "Pro show".into(),
        version,
        channels: (1..=3)
            .map(|id| Channel {
                id,
                name: format!("Ch {id}"),
                color: "#336699".into(),
            })
            .collect(),
        members: vec![alice, bob, carol, talent, publisher],
        feeds: vec![Feed {
            id: 1,
            name: "Program".into(),
            color: "#aa3300".into(),
            publisher: PUB.into(),
        }],
        ifbs: vec![Ifb {
            id: 1,
            name: "Talent IFB".into(),
            talent: TALENT.into(),
        }],
        ifb_duck_db: connect_proto::DEFAULT_DUCK_DB,
        slug: None,
    }
}

pub fn feed_assign(feed: FeedId) -> FeedAssign {
    FeedAssign {
        feed,
        level_db: 0.0,
        pan: 0.0,
    }
}

/// A server serving [`pro_config`].
pub async fn pro_server() -> Server {
    server_with(
        test_config(),
        Arc::new(StaticShowSource::new(vec![pro_config(1)])),
    )
    .await
}

fn fixture_key() -> SigningKey {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/connect-test-key.jwk.json"
    );
    let jwk: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let d = URL_SAFE_NO_PAD.decode(jwk["d"].as_str().unwrap()).unwrap();
    SigningKey::from_slice(&d).unwrap()
}

pub fn fixture_jwks() -> Jwks {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/connect-test-key.jwk.json"
    );
    let mut jwk: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    jwk.as_object_mut().unwrap().remove("d");
    Jwks::from_json(serde_json::json!({ "keys": [jwk] }).to_string().as_bytes()).unwrap()
}

pub fn verifier() -> Verifier {
    Verifier::new(fixture_jwks(), CONNECT_ISS)
}

pub fn now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

static JTI: AtomicU64 = AtomicU64::new(1);

/// A fresh 128-bit jti.
fn jti() -> String {
    let n = JTI.fetch_add(1, Ordering::Relaxed);
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;
    let mut b = [0u8; 16];
    b[..8].copy_from_slice(&n.to_be_bytes());
    b[8..].copy_from_slice(&(t ^ std::process::id() as u64).to_be_bytes());
    URL_SAFE_NO_PAD.encode(b)
}

/// A join token for `sub` on `show`, signed with the committed test key.
pub fn token_for(sub: &str, show: &str) -> String {
    token_with_kid(sub, show, "connect-test-1")
}

/// Signed with the committed test key, naming key id `kid`.
pub fn token_with_kid(sub: &str, show: &str, kid: &str) -> String {
    token_custom(sub, show, ORG, kid)
}

/// Signed with the committed test key, for `org` and key id `kid`.
pub fn token_custom(sub: &str, show: &str, org: &str, kid: &str) -> String {
    let iat = now_s();
    let header = serde_json::json!({"alg": "ES256", "typ": "cj+jwt", "kid": kid});
    let claims = serde_json::json!({
        "iss": CONNECT_ISS, "aud": "connect-node", "sub": sub, "show": show, "org": org,
        "name": "Tester", "iat": iat, "exp": iat + 120, "jti": jti(),
    });
    let input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let sig: Signature = fixture_key().sign(input.as_bytes());
    format!("{input}.{}", URL_SAFE_NO_PAD.encode(sig.to_bytes()))
}

pub fn token(sub: &str) -> String {
    token_for(sub, SHOW)
}

/// Loopback test config: ephemeral ports, a JWKS URL that is never reachable.
pub fn test_config() -> ServerConfig {
    ServerConfig {
        http_addr: "127.0.0.1:0".parse().unwrap(),
        udp_addr: "127.0.0.1:0".parse().unwrap(),
        public_ip: "127.0.0.1".parse().unwrap(),
        worker_url: "http://127.0.0.1:9/".parse().unwrap(),
        node_secret: NODE_SECRET.into(),
        jwks_url: "http://127.0.0.1:9/.well-known/jwks.json".parse().unwrap(),
        iss: CONNECT_ISS.into(),
        node_id: None,
    }
}

pub struct Server {
    pub started: Started,
    pub shows: Arc<StaticShowSource>,
    pub shutdown: CancellationToken,
}

impl Server {
    pub fn ws(&self) -> SocketAddr {
        self.started.http
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

pub async fn server_with(cfg: ServerConfig, shows: Arc<StaticShowSource>) -> Server {
    server_with_tally(cfg, shows, Arc::new(StaticTallySource::default())).await
}

/// [`server_with`] with this tally source.
pub async fn server_with_tally(
    cfg: ServerConfig,
    shows: Arc<StaticShowSource>,
    tally: Arc<dyn TallySource>,
) -> Server {
    let shutdown = CancellationToken::new();
    let src: Arc<dyn ShowSource> = shows.clone();
    let started = connect_server::start(cfg, src, tally, verifier(), shutdown.clone())
        .await
        .expect("server starts");
    Server {
        started,
        shows,
        shutdown,
    }
}

pub async fn server() -> Server {
    server_with(
        test_config(),
        Arc::new(StaticShowSource::new(vec![show_config(1)])),
    )
    .await
}

pub struct Ws {
    s: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

pub const RECV_TIMEOUT: Duration = Duration::from_secs(5);

impl Ws {
    pub async fn connect(addr: SocketAddr) -> Ws {
        let (s, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
            .await
            .expect("ws connect");
        Ws { s }
    }

    /// Connects with a 4 KiB receive buffer, so a client that stops reading backs the server up fast.
    pub async fn connect_small_buffer(addr: SocketAddr) -> Ws {
        let sock = tokio::net::TcpSocket::new_v4().unwrap();
        sock.set_recv_buffer_size(4096).unwrap();
        let stream = sock.connect(addr).await.unwrap();
        let (s, _) = tokio_tungstenite::client_async(
            format!("ws://{addr}/ws"),
            MaybeTlsStream::Plain(stream),
        )
        .await
        .expect("ws connect");
        Ws { s }
    }

    /// Sends `json` as fast as the socket takes it, never reading, until the task is aborted or the
    /// socket fails.
    pub fn flood(mut self, json: String) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            while self
                .s
                .send(Message::Text(json.clone().into()))
                .await
                .is_ok()
            {}
        })
    }

    pub async fn send(&mut self, m: &ClientMsg) {
        self.send_raw(&serde_json::to_string(m).unwrap()).await;
    }

    pub async fn send_raw(&mut self, json: &str) {
        self.s
            .send(Message::Text(json.into()))
            .await
            .expect("ws send");
    }

    /// The next server message within `t`, or `None` (timeout, close).
    pub async fn try_recv(&mut self, t: Duration) -> Option<ServerMsg> {
        let deadline = tokio::time::Instant::now() + t;
        loop {
            let m = tokio::time::timeout_at(deadline, self.s.next())
                .await
                .ok()??;
            match m {
                Ok(Message::Text(t)) => {
                    return Some(serde_json::from_str(&t).expect("server message parses"));
                }
                Ok(Message::Close(_)) | Err(_) => return None,
                Ok(_) => continue,
            }
        }
    }

    pub async fn recv(&mut self) -> ServerMsg {
        self.try_recv(RECV_TIMEOUT)
            .await
            .expect("server message within 5 s")
    }

    /// Skips messages until `pred` matches, within `t`.
    pub async fn until(
        &mut self,
        t: Duration,
        mut pred: impl FnMut(&ServerMsg) -> bool,
    ) -> ServerMsg {
        let deadline = Instant::now() + t;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.try_recv(left).await {
                Some(m) if pred(&m) => return m,
                Some(_) => continue,
                None => panic!("no matching message within {t:?}"),
            }
        }
    }

    /// Whether the server closes the socket within `t` (messages before the close are skipped).
    pub async fn closed_within(&mut self, t: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + t;
        loop {
            match tokio::time::timeout_at(deadline, self.s.next()).await {
                Err(_) => return false,
                Ok(None) | Ok(Some(Err(_))) | Ok(Some(Ok(Message::Close(_)))) => return true,
                Ok(Some(Ok(_))) => continue,
            }
        }
    }

    /// Reads (and so answers pings) until the task is aborted, which drops the socket.
    pub fn keep_reading(mut self) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move { while let Some(Ok(_)) = self.s.next().await {} })
    }

    pub async fn close(mut self) {
        let _ = self.s.close(None).await;
    }
}

/// A str0m peer offering a sendrecv voice m-line (and, from [`offerer_with_feed`], a second
/// audio m-line for the feed uplink) from a loopback UDP socket.
pub struct Offerer {
    pub rtc: Rtc,
    pub pending: SdpPendingOffer,
    pub mid: Mid,
    pub feed_mid: Option<Mid>,
    pub socket: UdpSocket,
    pub sdp: String,
}

pub fn offerer() -> Offerer {
    offerer_with(&[])
}

/// Voice sendrecv plus a feed m-line offered `sendonly`, as the web panel offers it.
pub fn offerer_with_feed() -> Offerer {
    offerer_with(&[Direction::SendOnly])
}

/// Voice sendrecv, then one more audio m-line per entry of `extra`, in that direction.
pub fn offerer_with(extra: &[Direction]) -> Offerer {
    str0m::crypto::from_feature_flags().install_process_default();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut rtc = Rtc::builder().build(Instant::now());
    rtc.add_local_candidate(Candidate::host(socket.local_addr().unwrap(), "udp").unwrap());
    let mut api = rtc.sdp_api();
    let mid = api.add_media(MediaKind::Audio, Direction::SendRecv, None, None, None);
    let mut feed_mid = None;
    for &d in extra {
        let m = api.add_media(MediaKind::Audio, d, None, None, None);
        feed_mid.get_or_insert(m);
    }
    let (offer, pending) = api.apply().unwrap();
    let sdp = offer.to_sdp_string();
    Offerer {
        rtc,
        pending,
        mid,
        feed_mid,
        socket,
        sdp,
    }
}

pub fn offer_sdp() -> String {
    offerer().sdp
}

pub fn hello(token: String, sdp_offer: String) -> ClientMsg {
    ClientMsg::Hello {
        v: PROTOCOL_VERSION,
        token,
        sdp_offer,
    }
}

pub struct Joined {
    pub ws: Ws,
    pub session: SessionId,
    pub sdp_answer: String,
    pub show: ShowView,
}

/// Joins as `sub` with `sdp`; panics unless the answer is `Welcome`.
pub async fn join_with(addr: SocketAddr, sub: &str, sdp: String) -> Joined {
    join_on(Ws::connect(addr).await, sub, token(sub), sdp).await
}

/// Joins on an open socket with `token`; panics unless the answer is `Welcome`.
pub async fn join_on(mut ws: Ws, sub: &str, token: String, sdp: String) -> Joined {
    ws.send(&hello(token, sdp)).await;
    match ws.recv().await {
        ServerMsg::Welcome {
            session,
            member,
            sdp_answer,
            show,
        } => {
            assert_eq!(member, sub);
            Joined {
                ws,
                session,
                sdp_answer,
                show,
            }
        }
        other => panic!("expected Welcome, got {other:?}"),
    }
}

pub async fn join(addr: SocketAddr, sub: &str) -> Joined {
    join_with(addr, sub, offer_sdp()).await
}

/// Talking entry for `ch`, empty when nobody talks there.
pub fn talking_on(m: &ServerMsg, ch: ChannelId) -> Option<Vec<SessionId>> {
    match m {
        ServerMsg::Talking { channels, .. } => Some(
            channels
                .iter()
                .find(|(c, _)| *c == ch)
                .map(|(_, s)| s.clone())
                .unwrap_or_default(),
        ),
        _ => None,
    }
}

/// A connected str0m peer running on its own thread.
pub struct MediaPeer {
    stop: Arc<AtomicBool>,
    pub connected: Arc<AtomicBool>,
    pub received: Arc<AtomicU64>,
    tx: mpsc::Sender<(bool, Vec<u8>)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl MediaPeer {
    /// Accepts the server's answer and drives ICE, DTLS and RTP on a thread.
    pub fn start(mut o: Offerer, sdp_answer: &str) -> MediaPeer {
        let answer = SdpAnswer::from_sdp_string(sdp_answer).unwrap();
        o.rtc.sdp_api().accept_answer(o.pending, answer).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let connected = Arc::new(AtomicBool::new(false));
        let received = Arc::new(AtomicU64::new(0));
        let (tx, rx) = mpsc::channel::<(bool, Vec<u8>)>();
        let thread = {
            let (stop, connected, received) = (stop.clone(), connected.clone(), received.clone());
            std::thread::spawn(move || {
                peer_loop(
                    o.rtc, o.socket, o.mid, o.feed_mid, rx, stop, connected, received,
                )
            })
        };
        MediaPeer {
            stop,
            connected,
            received,
            tx,
            thread: Some(thread),
        }
    }

    pub fn wait_connected(&self, t: Duration) -> bool {
        let deadline = Instant::now() + t;
        while Instant::now() < deadline {
            if self.connected.load(Ordering::SeqCst) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    /// Sends one RTP packet with exactly this payload (empty = padding-only).
    pub fn send_rtp(&self, payload: Vec<u8>) {
        self.tx.send((false, payload)).unwrap();
    }

    /// Sends one RTP packet on the feed m-line.
    pub fn send_feed_rtp(&self, payload: Vec<u8>) {
        self.tx.send((true, payload)).unwrap();
    }
}

impl Drop for MediaPeer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn peer_loop(
    mut rtc: Rtc,
    socket: UdpSocket,
    voice_mid: Mid,
    feed_mid: Option<Mid>,
    rx: mpsc::Receiver<(bool, Vec<u8>)>,
    stop: Arc<AtomicBool>,
    connected: Arc<AtomicBool>,
    received: Arc<AtomicU64>,
) {
    let local = socket.local_addr().unwrap();
    let mut buf = vec![0u8; 2000];
    // Per m-line (voice, feed): sequence number and RTP time.
    let mut clocks = [(1000u64, 48_000u32), (5000u64, 96_000u32)];
    while !stop.load(Ordering::SeqCst) {
        while let Ok((feed, payload)) = rx.try_recv() {
            let mid = match (feed, feed_mid) {
                (false, _) => voice_mid,
                (true, Some(m)) => m,
                (true, None) => continue,
            };
            let (seq, time) = &mut clocks[usize::from(feed)];
            let pt = rtc.writer(mid).and_then(|w| {
                w.payload_params()
                    .find(|p| p.spec().codec == Codec::Opus)
                    .map(|p| p.pt())
            });
            let Some(pt) = pt else { continue };
            let mut api = rtc.direct_api();
            if let Some(stream) = api.stream_tx_by_mid(mid, None) {
                let s: SeqNo = (*seq).into();
                stream.write_rtp(RtpWrite::new(pt, s, *time, Instant::now(), payload));
                *seq += 1;
                *time = time.wrapping_add(480);
            }
        }
        let timeout = loop {
            match rtc.poll_output() {
                Ok(Output::Timeout(t)) => break t,
                Ok(Output::Transmit(t)) => {
                    let _ = socket.send_to(&t.contents, t.destination);
                }
                Ok(Output::Event(Event::Connected)) => connected.store(true, Ordering::SeqCst),
                Ok(Output::Event(Event::IceConnectionStateChange(
                    IceConnectionState::Disconnected,
                ))) => {
                    return;
                }
                Ok(Output::Event(Event::MediaData(_))) => {
                    received.fetch_add(1, Ordering::Relaxed);
                }
                Ok(Output::Event(_)) => {}
                Err(_) => return,
            }
        };
        let wait = timeout
            .saturating_duration_since(Instant::now())
            .clamp(Duration::from_millis(1), Duration::from_millis(5));
        socket.set_read_timeout(Some(wait)).unwrap();
        match socket.recv_from(&mut buf) {
            Ok((n, source)) => {
                if let Ok(r) = Receive::new(Protocol::Udp, source, local, &buf[..n]) {
                    let _ = rtc.handle_input(Input::Receive(Instant::now(), r));
                }
            }
            Err(_) => {
                let _ = rtc.handle_input(Input::Timeout(Instant::now()));
            }
        }
    }
}

/// One 10 ms Opus frame of a 440 Hz tone, mono, as the clients send.
pub fn opus_frames(n: usize) -> Vec<Vec<u8>> {
    let mut enc =
        opus::Encoder::new(48_000, opus::Channels::Mono, opus::Application::Voip).unwrap();
    enc.set_inband_fec(true).unwrap();
    let mut out = Vec::new();
    let mut buf = [0u8; 1500];
    for f in 0..n {
        let pcm: Vec<f32> = (0..480)
            .map(|i| {
                let t = (f * 480 + i) as f32 / 48_000.0;
                0.3 * (2.0 * std::f32::consts::PI * 440.0 * t).sin()
            })
            .collect();
        let len = enc.encode_float(&pcm, &mut buf).unwrap();
        out.push(buf[..len].to_vec());
    }
    out
}

/// `Talking.ifbs` entry for `ifb`, empty when nobody keys it.
pub fn ifb_talking(m: &ServerMsg, ifb: IfbId) -> Option<Vec<SessionId>> {
    match m {
        ServerMsg::Talking { ifbs, .. } => Some(
            ifbs.iter()
                .find(|(i, _)| *i == ifb)
                .map(|(_, s)| s.clone())
                .unwrap_or_default(),
        ),
        _ => None,
    }
}

/// Sends a ping and waits for its pong: true while the session is up (every message the node
/// queued before the pong is skipped).
pub async fn still_up(ws: &mut Ws) -> bool {
    ws.send(&ClientMsg::Ping { t: 7.0 }).await;
    loop {
        match ws.try_recv(RECV_TIMEOUT).await {
            Some(ServerMsg::Pong { .. }) => return true,
            Some(ServerMsg::Error { .. }) | None => return false,
            Some(_) => continue,
        }
    }
}

/// Every message within `t` (stops early when the socket closes).
pub async fn drain_for(ws: &mut Ws, t: Duration) -> Vec<ServerMsg> {
    let deadline = Instant::now() + t;
    let mut v = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return v;
        }
        match ws.try_recv(left).await {
            Some(m) => v.push(m),
            None => return v,
        }
    }
}
