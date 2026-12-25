//! Headless CoreVideo Connect client for end-to-end tests.
//!
//! A [`TestClient`] joins a node like a panel does: WebSocket `Hello` with a join token, a str0m
//! WebRTC peer (Opus only, DTLS-SRTP), then talk keys and calls over the WebSocket. Instead of a
//! microphone it sends the chirp probe ([`chirp::make_probe`]'s signal, generated as a stream), and
//! instead of a speaker it decodes and keeps everything it hears.
//!
//! Timing follows the latency spike's native client (docs/spikes/2026-12-latency-budget.md on
//! `spike/latency`), so the e2e latency gate measures what the spike measured:
//!
//! - Uplink: Opus mono VOIP, 32 kbit/s, 10 ms frames, in-band FEC on (tuned for 5% loss), DTX off.
//!   A software mic on its own thread encodes frame `k` at its absolute deadline `d0 + k * 10 ms`;
//!   that frame holds the samples "captured" over `[d_k - 10 ms, d_k)`, so a burst's emit time is
//!   the capture time of its onset sample. The network thread is woken by a 1-byte datagram, so a
//!   send never waits for a socket timeout. The talker, network and socket-reader threads all run
//!   at real-time priority ([`realtime_thread`]), as a browser's audio and WebRTC threads do: at
//!   default priority on a loaded 4-core CI runner the network thread put frames on the wire up
//!   to 10 ms late, the node's jitter buffer (0 ms extra delay at a talk's start, by design)
//!   concealed them, and bursts went undetected; a gate then failed for the harness, not the node.
//! - The socket is read by its own thread with a blocking `recv_from` and no timeout, handing
//!   datagrams to the network thread over a channel. Windows drops a UDP datagram that arrives as
//!   a `SO_RCVTIMEO` receive times out (the downlink lost one frame every few seconds per client
//!   on loopback, seen as a gap in the node's RTP sequence numbers at the socket), so the network
//!   thread waits on the channel, never on a socket timeout.
//! - Downlink: each packet is decoded the moment it arrives (str0m reordering off); a sample's
//!   arrival is its packet's arrival plus its position in the packet. The client's playout buffer is
//!   a fixed [`PLAYOUT_BUFFER`] (20 ms) after arrival: [`TestClient::played_at`].
//! - The WebSocket is read the whole time by a background task (the node drops clients that stop
//!   reading); messages queue for [`TestClient::next_msg`].
//! - Feed uplink ([`TestClient::join_with_feed`]): a second audio m-line, offered `sendonly`, fed
//!   by its own talker thread (the probe or a tone, Opus mono 64 kbit/s, 10 ms, FEC) on the same
//!   10 ms grid, as the web panel publishes program audio.
//! - Uplink packets are written with str0m's direct RTP API: the client numbers its own packets, so
//!   it can also send padding-only packets that take sequence numbers on the audio SSRC, as Chrome
//!   does when transport-cc is negotiated ([`TestClient::set_onset_padding`]).
//!
//! Join tokens are signed with the committed test key (`tests/fixtures/connect-test-key.jwk.json`):
//! [`sign_test_token`]. A node trusts that key only in test builds.

use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chirp::{DEFAULT_SEED, NoiseBed, SignalParams, burst_len, make_burst};
use connect_auth::{CONNECT_ISS, JOIN_AUD, JOIN_TYP, JoinClaims};
use connect_proto::{ClientMsg, MemberId, PROTOCOL_VERSION, ServerMsg, SessionId, ShowView};
use futures_util::SinkExt;
use futures_util::stream::{SplitSink, StreamExt};
use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use str0m::change::SdpAnswer;
use str0m::format::Codec;
use str0m::media::{Direction, MediaKind, Mid, Pt};
use str0m::net::{Protocol, Receive};
use str0m::rtp::RtpWrite;
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};
use tokio::net::TcpStream;
use tokio::sync::mpsc as tmpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

pub mod load;

/// Sample rate of everything.
pub const RATE: u32 = 48_000;
/// One 10 ms frame.
pub const FRAME: usize = 480;
/// The client's fixed playout buffer: a sample plays this long after its packet arrived.
pub const PLAYOUT_BUFFER: Duration = Duration::from_millis(20);
/// Uplink bitrate, bit/s.
pub const UP_BITRATE: i32 = 32_000;
/// Loss the uplink FEC is tuned for, percent (the spike's setting).
pub const UP_LOSS_PERC: i32 = 5;
/// A probe stops by itself after this long.
pub const MAX_PROBE: Duration = Duration::from_secs(600);
/// The first probe frame goes out at least this long after `start_probe`.
const PROBE_LEAD: Duration = Duration::from_millis(30);
/// How long `join` waits for media to connect.
const CONNECT_WAIT: Duration = Duration::from_secs(10);
/// The last part of a deadline sleep is spun.
const SPIN_US: u64 = 300;
/// Longest downlink gap concealed (frames); a longer one is not audio we lost but a stream restart.
const MAX_GAP_FRAMES: u64 = 100;

const FIXTURE_KEY: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/connect-test-key.jwk.json"
);

fn now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after 1970")
        .as_secs()
}

/// Claims for `sub` on `show` in `org`: issued now, 120 s life, a fresh `jti`.
pub fn test_claims(sub: &str, show: &str, org: &str) -> JoinClaims {
    static N: AtomicU64 = AtomicU64::new(1);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after 1970")
        .as_nanos() as u64;
    let mut b = [0u8; 16];
    b[..8].copy_from_slice(&n.to_be_bytes());
    b[8..].copy_from_slice(&(t ^ u64::from(std::process::id())).to_be_bytes());
    let iat = now_s();
    JoinClaims {
        sub: sub.into(),
        show: show.into(),
        org: org.into(),
        name: sub.into(),
        iat,
        exp: iat + connect_auth::MAX_LIFETIME_S,
        jti: URL_SAFE_NO_PAD.encode(b),
    }
}

/// A Connect join token for `claims`, signed with the committed test key (ES256 compact JWS,
/// `typ: cj+jwt`, `iss` Connect, `aud: connect-node`).
pub fn sign_test_token(claims: JoinClaims) -> String {
    let jwk: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(FIXTURE_KEY).expect("tests/fixtures/connect-test-key.jwk.json"),
    )
    .expect("fixture key is JSON");
    let d = URL_SAFE_NO_PAD
        .decode(jwk["d"].as_str().expect("fixture key has d"))
        .expect("fixture d is base64url");
    let key = SigningKey::from_slice(&d).expect("fixture d is a P-256 scalar");
    let kid = jwk["kid"].as_str().expect("fixture key has kid");
    let header = serde_json::json!({"alg": "ES256", "typ": JOIN_TYP, "kid": kid});
    let body = serde_json::json!({
        "iss": CONNECT_ISS, "aud": JOIN_AUD, "sub": claims.sub, "show": claims.show,
        "org": claims.org, "name": claims.name, "iat": claims.iat, "exp": claims.exp,
        "jti": claims.jti,
    });
    let input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(body.to_string())
    );
    let sig: Signature = key.sign(input.as_bytes());
    format!("{input}.{}", URL_SAFE_NO_PAD.encode(sig.to_bytes()))
}

/// The probe signal as an endless stream: exactly [`chirp::make_probe`]'s samples (noise bed from
/// [`DEFAULT_SEED`], a burst every period starting a quarter period in, up then down), so a test can
/// run a probe for as long as it likes.
pub struct ProbeStream {
    p: SignalParams,
    bed: NoiseBed,
    up: Vec<f32>,
    down: Vec<f32>,
    pos: usize,
}

impl ProbeStream {
    pub fn new(p: SignalParams) -> Self {
        assert!(p.period_ms > 0.0, "period_ms must be positive");
        Self {
            p,
            bed: NoiseBed::new(p.bed_dbfs, DEFAULT_SEED),
            up: make_burst(&p, true, RATE),
            down: make_burst(&p, false, RATE),
            pos: 0,
        }
    }

    /// Sample index where burst `k` starts (as `make_probe` places it).
    pub fn onset(p: &SignalParams, k: usize) -> usize {
        (p.period_ms * (0.25 + k as f64) * RATE as f64 / 1000.0).round() as usize
    }

    /// The next `out.len()` samples.
    pub fn fill(&mut self, out: &mut [f32]) {
        self.bed.fill(out);
        let (lo, hi) = (self.pos, self.pos + out.len());
        let n = self.up.len();
        // First burst that may still overlap `lo`.
        let mut k = ((lo as f64 * 1000.0 / RATE as f64 / self.p.period_ms) - 0.25)
            .floor()
            .max(0.0) as usize;
        k = k.saturating_sub(1);
        loop {
            let start = Self::onset(&self.p, k);
            if start >= hi {
                break;
            }
            if start + n > lo {
                let burst = if k.is_multiple_of(2) {
                    &self.up
                } else {
                    &self.down
                };
                for (i, &b) in burst.iter().enumerate() {
                    let at = start + i;
                    if (lo..hi).contains(&at) {
                        out[at - lo] += b;
                    }
                }
            }
            k += 1;
        }
        self.pos = hi;
    }
}

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// What the network thread decoded.
#[derive(Default)]
struct Rx {
    /// Left channel of every decoded frame, in RTP order (gaps concealed).
    samples: Vec<f32>,
    /// (first sample index, arrival) per decoded frame.
    frames: Vec<(usize, Instant)>,
    last_rtp: Option<u64>,
    /// Frames missing from the RTP sequence (concealed when at most [`MAX_GAP_FRAMES`]).
    missing: u64,
}

/// State shared by the client, its network thread and its talker threads.
struct Shared {
    stop: AtomicBool,
    connected: AtomicBool,
    closed: AtomicBool,
    rx: Mutex<Rx>,
    /// Onset capture time of every burst whose last sample has gone out, current probe.
    emitted: Mutex<Vec<Instant>>,
    /// The same for the feed track's probe.
    feed_emitted: Mutex<Vec<Instant>>,
    /// Uplink drop probability, parts per million.
    loss_ppm: AtomicU64,
    sent: AtomicU64,
    dropped: AtomicU64,
    /// Padding-only packets sent before each of a burst's first frames (0: none).
    onset_padding: AtomicU64,
}

/// One encoded uplink frame for the network thread.
struct OutFrame {
    data: Vec<u8>,
    rtp: u64,
    /// On the feed m-line (else the voice m-line).
    feed: bool,
    /// Send a padding-only packet (same SSRC, next sequence number, the previous packet's RTP
    /// time) just before this frame.
    pad_before: bool,
    /// DIAG: when the talker queued it.
    queued: Instant,
}

/// DIAG: seconds since the Unix epoch (mod 1000).
fn diag_t() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
        % 1000.0
}

/// What a talker thread sends.
enum Source {
    Probe(Box<ProbeStream>),
    /// A sine: phase and phase step in cycles, peak amplitude.
    Tone {
        phase: f64,
        step: f64,
        amp: f32,
    },
}

impl Source {
    fn fill(&mut self, out: &mut [f32]) {
        match self {
            Source::Probe(p) => p.fill(out),
            Source::Tone { phase, step, amp } => {
                for v in out {
                    *v = *amp * (std::f64::consts::TAU * *phase).sin() as f32;
                    *phase = (*phase + *step).fract();
                }
            }
        }
    }
}

/// Feed uplink encoder: as the web panel sends program audio (plan: Opus mono 64 kbit/s, 10 ms,
/// FEC on).
pub const FEED_BITRATE: i32 = 64_000;

/// One uplink: the voice m-line (the mic) or the feed m-line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Uplink {
    Voice,
    Feed,
}

/// Wakes the network thread out of its socket wait with a 1-byte datagram (never valid STUN,
/// DTLS or RTP; the thread recognises its source).
struct Waker {
    sock: UdpSocket,
    target: SocketAddr,
}

impl Waker {
    fn wake(&self) {
        let _ = self.sock.send_to(&[0u8], self.target);
    }
}

struct Talker {
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

/// A joined, media-connected headless client. Dropping it leaves the show.
pub struct TestClient {
    session: SessionId,
    member: MemberId,
    show: ShowView,
    sink: tokio::sync::Mutex<SplitSink<WsStream, Message>>,
    msgs: tmpsc::UnboundedReceiver<ServerMsg>,
    reader: tokio::task::JoinHandle<()>,
    shared: Arc<Shared>,
    frames: mpsc::Sender<OutFrame>,
    waker: Arc<Waker>,
    net: Option<std::thread::JoinHandle<()>>,
    talker: Mutex<Option<Talker>>,
    /// Sends on the feed m-line ([`TestClient::join_with_feed`]).
    feed_talker: Mutex<Option<Talker>>,
    has_feed: bool,
    /// The talker's 10 ms grid (and RTP time zero).
    grid: Instant,
}

impl TestClient {
    /// Joins the node at `ws` (`ws://{ws}/ws`) with `token`, and waits until media is connected.
    /// An `Error` instead of `Welcome` is an error here.
    pub async fn join(ws: SocketAddr, token: &str) -> Result<Self> {
        Self::join_inner(ws, token, false).await
    }

    /// [`TestClient::join`], offering a second audio m-line (`sendonly`) for the feed uplink, as
    /// the web panel does. Publishing is a separate `FeedPublish`.
    pub async fn join_with_feed(ws: SocketAddr, token: &str) -> Result<Self> {
        Self::join_inner(ws, token, true).await
    }

    async fn join_inner(ws: SocketAddr, token: &str, with_feed: bool) -> Result<Self> {
        str0m::crypto::from_feature_flags().install_process_default();
        hires_process();
        let (mut stream, _) = tokio_tungstenite::connect_async(format!("ws://{ws}/ws"))
            .await
            .with_context(|| format!("WebSocket connect to {ws}"))?;

        let bind_ip = if ws.ip().is_loopback() {
            ws.ip()
        } else {
            [0, 0, 0, 0].into()
        };
        let socket = UdpSocket::bind(SocketAddr::new(bind_ip, 0)).context("bind media socket")?;
        let local = socket.local_addr()?;
        let mut rtc = Rtc::builder()
            // Decode at arrival: str0m never holds audio back.
            .set_reordering_size_audio(0)
            .build(Instant::now());
        rtc.add_local_candidate(Candidate::host(local, "udp").context("host candidate")?);
        let mut api = rtc.sdp_api();
        let mid = api.add_media(MediaKind::Audio, Direction::SendRecv, None, None, None);
        let feed_mid = with_feed
            .then(|| api.add_media(MediaKind::Audio, Direction::SendOnly, None, None, None));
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
        let (session, member, sdp_answer, show) = loop {
            let m = tokio::time::timeout(Duration::from_secs(10), stream.next())
                .await
                .context("no answer to Hello within 10 s")?;
            match m {
                Some(Ok(Message::Text(t))) => match serde_json::from_str::<ServerMsg>(&t)? {
                    ServerMsg::Welcome {
                        session,
                        member,
                        sdp_answer,
                        show,
                    } => break (session, member, sdp_answer, show),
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

        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            connected: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            rx: Mutex::new(Rx::default()),
            emitted: Mutex::new(Vec::new()),
            feed_emitted: Mutex::new(Vec::new()),
            loss_ppm: AtomicU64::new(0),
            sent: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            onset_padding: AtomicU64::new(0),
        });

        let (sink, mut source) = stream.split();
        let (msg_tx, msgs) = tmpsc::unbounded_channel();
        let reader = {
            let shared = shared.clone();
            tokio::spawn(async move {
                // Read the whole time: the node drops a client whose socket backs up.
                while let Some(m) = source.next().await {
                    match m {
                        Ok(Message::Text(t)) => {
                            if let Ok(m) = serde_json::from_str::<ServerMsg>(&t) {
                                let _ = msg_tx.send(m);
                            }
                        }
                        Ok(Message::Close(_)) | Err(_) => break,
                        Ok(_) => {}
                    }
                }
                shared.closed.store(true, Ordering::SeqCst);
            })
        };

        let waker_sock = UdpSocket::bind(SocketAddr::new(local.ip(), 0))?;
        let waker = Arc::new(Waker {
            sock: waker_sock,
            target: local,
        });
        let (frames, frames_rx) = mpsc::channel();
        let net = {
            let shared = shared.clone();
            let waker_addr = waker.sock.local_addr()?;
            std::thread::Builder::new()
                .name(format!("tc-net-{session}"))
                .spawn(move || {
                    net_loop(rtc, socket, mid, feed_mid, shared, frames_rx, waker_addr)
                })?
        };

        let deadline = Instant::now() + CONNECT_WAIT;
        while !shared.connected.load(Ordering::SeqCst) {
            if Instant::now() > deadline {
                shared.stop.store(true, Ordering::SeqCst);
                waker.wake();
                bail!("media did not connect within {CONNECT_WAIT:?}");
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }

        Ok(TestClient {
            session,
            member,
            show,
            sink: tokio::sync::Mutex::new(sink),
            msgs,
            reader,
            shared,
            frames,
            waker,
            net: Some(net),
            talker: Mutex::new(None),
            feed_talker: Mutex::new(None),
            has_feed: with_feed,
            grid: Instant::now(),
        })
    }

    pub fn session(&self) -> SessionId {
        self.session
    }

    pub fn member(&self) -> &str {
        &self.member
    }

    /// The show as `Welcome` described it.
    pub fn show(&self) -> &ShowView {
        &self.show
    }

    /// Whether the node has closed the WebSocket.
    pub fn closed(&self) -> bool {
        self.shared.closed.load(Ordering::SeqCst)
    }

    /// Sends a control message. Panics if the socket is gone.
    pub async fn send(&self, m: ClientMsg) {
        let json = serde_json::to_string(&m).expect("ClientMsg serialises");
        self.sink
            .lock()
            .await
            .send(Message::Text(json.into()))
            .await
            .expect("WebSocket send");
    }

    /// The next server message (they queue from join on). Panics once the socket has closed and
    /// the queue is empty.
    pub async fn next_msg(&mut self) -> ServerMsg {
        self.msgs
            .recv()
            .await
            .expect("WebSocket closed with no message left")
    }

    /// Skips messages until `pred` matches; panics after `t`.
    pub async fn wait_for(
        &mut self,
        t: Duration,
        mut pred: impl FnMut(&ServerMsg) -> bool,
    ) -> ServerMsg {
        let deadline = tokio::time::Instant::now() + t;
        loop {
            match tokio::time::timeout_at(deadline, self.next_msg()).await {
                Ok(m) if pred(&m) => return m,
                Ok(_) => continue,
                Err(_) => panic!("{}: no matching message within {t:?}", self.member),
            }
        }
    }

    /// Starts the probe on the talker's 10 ms grid (see [`TestClient::start_probe_at_phase`]).
    pub fn start_probe(&self, p: SignalParams) -> Vec<Instant> {
        self.start_probe_at_phase(p, Duration::ZERO)
    }

    /// Starts sending the probe (replacing a running one): frame deadlines are this client's 10 ms
    /// grid plus `phase` (below 10 ms). Returns the capture time of every burst onset the probe
    /// will play if it runs its full [`MAX_PROBE`]; [`TestClient::probe_emitted`] says which went out.
    pub fn start_probe_at_phase(&self, p: SignalParams, phase: Duration) -> Vec<Instant> {
        self.start_talker(Uplink::Voice, Some(p), None, phase)
    }

    /// Starts sending the probe on the feed m-line (replacing what it sent), on the 10 ms grid.
    /// Returns the capture time of every burst onset it will play in [`MAX_PROBE`];
    /// [`TestClient::feed_emitted`] says which went out. Panics unless joined with
    /// [`TestClient::join_with_feed`].
    pub fn start_feed_probe(&self, p: SignalParams) -> Vec<Instant> {
        self.start_talker(Uplink::Feed, Some(p), None, Duration::ZERO)
    }

    /// Starts sending a sine of `hz` at a peak of `dbfs` (dB below full scale) on the feed m-line,
    /// replacing what it sent.
    pub fn start_feed_tone(&self, hz: f32, dbfs: f32) {
        self.start_talker(Uplink::Feed, None, Some((hz, dbfs)), Duration::ZERO);
    }

    /// Stops the feed m-line's sender (no more feed audio until the next start).
    pub fn stop_feed(&self) {
        if let Some(t) = self.feed_talker.lock().unwrap().take() {
            t.stop.store(true, Ordering::SeqCst);
            let _ = t.thread.join();
        }
    }

    /// Onset capture times of the feed probe's bursts that have gone out completely.
    pub fn feed_emitted(&self) -> Vec<Instant> {
        self.shared.feed_emitted.lock().unwrap().clone()
    }

    /// Starts a talker thread on `uplink` sending the probe `p` or the tone `(hz, dbfs)`.
    fn start_talker(
        &self,
        uplink: Uplink,
        p: Option<SignalParams>,
        tone: Option<(f32, f32)>,
        phase: Duration,
    ) -> Vec<Instant> {
        assert!(phase < Duration::from_millis(10), "phase below one frame");
        let feed = uplink == Uplink::Feed;
        assert!(!feed || self.has_feed, "join_with_feed first");
        let emitted = if feed {
            self.stop_feed();
            &self.shared.feed_emitted
        } else {
            self.stop_probe();
            &self.shared.emitted
        };
        emitted.lock().unwrap().clear();
        let tick = Duration::from_millis(10);
        let since = (Instant::now() + PROBE_LEAD).duration_since(self.grid);
        let j = since
            .saturating_sub(phase)
            .as_nanos()
            .div_ceil(tick.as_nanos()) as u32;
        let d0 = self.grid + tick * j + phase;
        let cap0 = d0 - tick;
        let rtp0 =
            (d0.duration_since(self.grid).as_nanos() * u128::from(RATE) / 1_000_000_000) as u64;
        let at = |sample: usize| {
            cap0 + Duration::from_nanos(sample as u64 * 1_000_000_000 / u64::from(RATE))
        };

        let total = (MAX_PROBE.as_secs_f64() * RATE as f64) as usize;
        let (source, plan) = match (p, tone) {
            (Some(p), _) => {
                let blen = burst_len(&p, RATE);
                let plan: Vec<(Instant, usize, usize)> = (0..)
                    .map(|k| ProbeStream::onset(&p, k))
                    .take_while(|&s| s + blen <= total)
                    .map(|s| (at(s), s, s + blen))
                    .collect();
                (Source::Probe(Box::new(ProbeStream::new(p))), plan)
            }
            (None, Some((hz, dbfs))) => (
                Source::Tone {
                    phase: 0.0,
                    step: f64::from(hz) / f64::from(RATE),
                    amp: 10f32.powf(-dbfs.abs() / 20.0),
                },
                Vec::new(),
            ),
            (None, None) => unreachable!("a probe or a tone"),
        };
        let emits = plan.iter().map(|&(e, _, _)| e).collect();

        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let job = TalkJob {
                source,
                feed,
                d0,
                rtp0,
                total,
                plan,
                onset_padding: self.shared.onset_padding.load(Ordering::SeqCst) as usize,
                stop: stop.clone(),
                shared: self.shared.clone(),
                frames: self.frames.clone(),
                waker: self.waker.clone(),
            };
            let name = if feed { "tc-feed" } else { "tc-talk" };
            std::thread::Builder::new()
                .name(format!("{name}-{}", self.session))
                .spawn(move || talker_loop(job))
                .expect("talker thread")
        };
        let slot = if feed {
            &self.feed_talker
        } else {
            &self.talker
        };
        *slot.lock().unwrap() = Some(Talker { stop, thread });
        emits
    }

    /// Stops the probe (no more audio is sent until the next start).
    pub fn stop_probe(&self) {
        if let Some(t) = self.talker.lock().unwrap().take() {
            t.stop.store(true, Ordering::SeqCst);
            let _ = t.thread.join();
        }
    }

    /// Onset capture times of the current probe's bursts that have gone out completely (sent or,
    /// with [`TestClient::set_send_loss`], dropped on purpose).
    pub fn probe_emitted(&self) -> Vec<Instant> {
        self.shared.emitted.lock().unwrap().clone()
    }

    /// Drops this fraction of outgoing audio packets at random (seeded, so a run is replayable),
    /// after encryption, as a lossy network would.
    pub fn set_send_loss(&self, fraction: f64) {
        let ppm = (fraction.clamp(0.0, 1.0) * 1e6).round() as u64;
        self.shared.loss_ppm.store(ppm, Ordering::SeqCst);
    }

    /// Sends `n` padding-only RTP packets around each probe burst's onset, on the SSRC the probe
    /// talks on, interleaved with the burst's first `n` frames: each takes the next sequence
    /// number and repeats the previous packet's RTP time. This is what Chrome sends when the offer
    /// negotiates transport-cc (send-side bandwidth probing as the audio bitrate steps up at a
    /// talk onset; seen in the browser e2e, 2026-12-24). Applies to probes started afterwards.
    pub fn set_onset_padding(&self, n: usize) {
        self.shared.onset_padding.store(n as u64, Ordering::SeqCst);
    }

    /// (audio packets sent, audio packets dropped by [`TestClient::set_send_loss`]).
    pub fn send_stats(&self) -> (u64, u64) {
        let dropped = self.shared.dropped.load(Ordering::SeqCst);
        (self.shared.sent.load(Ordering::SeqCst) + dropped, dropped)
    }

    /// Everything heard so far: the left channel at 48 kHz from the first downlink frame on (lost
    /// frames concealed), and the time its first sample plays (arrival + [`PLAYOUT_BUFFER`]).
    pub fn received(&self) -> (Vec<f32>, Instant) {
        let rx = self.shared.rx.lock().unwrap();
        let first = rx
            .frames
            .first()
            .map_or_else(Instant::now, |&(_, a)| a + PLAYOUT_BUFFER);
        (rx.samples.clone(), first)
    }

    /// Downlink frames that never arrived (gaps in the node's RTP time), since joining. On loopback
    /// the node loses none.
    pub fn downlink_missing(&self) -> u64 {
        self.shared.rx.lock().unwrap().missing
    }

    /// When sample `index` (fractional, of [`TestClient::received`]) plays: its frame's arrival plus
    /// its offset in the frame plus [`PLAYOUT_BUFFER`]. `None` past the end.
    pub fn played_at(&self, index: f64) -> Option<Instant> {
        let rx = self.shared.rx.lock().unwrap();
        if index < 0.0 || index >= rx.samples.len() as f64 {
            return None;
        }
        let i = index as usize;
        let f = rx.frames.partition_point(|&(start, _)| start <= i) - 1;
        let (start, arrival) = rx.frames[f];
        Some(
            arrival
                + Duration::from_secs_f64((index - start as f64) / RATE as f64)
                + PLAYOUT_BUFFER,
        )
    }

    /// Index of the first received sample whose frame arrived at or after `t` (the length when
    /// none has yet).
    pub fn index_at(&self, t: Instant) -> usize {
        let rx = self.shared.rx.lock().unwrap();
        let f = rx.frames.partition_point(|&(_, a)| a < t);
        rx.frames.get(f).map_or(rx.samples.len(), |&(s, _)| s)
    }
}

impl Drop for TestClient {
    fn drop(&mut self) {
        self.stop_probe();
        self.stop_feed();
        self.shared.stop.store(true, Ordering::SeqCst);
        self.waker.wake();
        if let Some(t) = self.net.take() {
            let _ = t.join();
        }
        self.reader.abort();
    }
}

/// One datagram read off the client's socket.
struct Datagram {
    at: Instant,
    source: SocketAddr,
    data: Vec<u8>,
}

/// Reads the socket with a blocking receive and no timeout (see the module docs: Windows drops a
/// datagram that arrives as a timed receive gives up) and hands every datagram, arrival-stamped,
/// to the network thread. Ends at `stop` (the waker's datagram wakes it) or when the network
/// thread is gone.
fn socket_reader(socket: UdpSocket, shared: Arc<Shared>, out: mpsc::Sender<Datagram>) {
    realtime_thread();
    let _ = socket.set_read_timeout(None);
    let mut buf = vec![0u8; 2048];
    while !shared.stop.load(Ordering::SeqCst) {
        match socket.recv_from(&mut buf) {
            Ok((n, source)) => {
                let d = Datagram {
                    at: Instant::now(),
                    source,
                    data: buf[..n].to_vec(),
                };
                if out.send(d).is_err() {
                    return;
                }
            }
            // A Windows ICMP reset (a datagram this socket sent was refused): nothing was lost.
            Err(_) => continue,
        }
    }
}

/// What one talker thread runs.
struct TalkJob {
    source: Source,
    /// On the feed m-line (else voice).
    feed: bool,
    d0: Instant,
    rtp0: u64,
    total: usize,
    /// Probe bursts: (onset capture time, onset sample index, sample index just past the burst).
    plan: Vec<(Instant, usize, usize)>,
    /// Padding-only packets before each of a burst's first frames.
    onset_padding: usize,
    stop: Arc<AtomicBool>,
    shared: Arc<Shared>,
    frames: mpsc::Sender<OutFrame>,
    waker: Arc<Waker>,
}

fn talker_loop(job: TalkJob) {
    let TalkJob {
        mut source,
        feed,
        d0,
        rtp0,
        total,
        plan,
        onset_padding,
        stop,
        shared,
        frames,
        waker,
    } = job;
    realtime_thread();
    let (app, bitrate) = if feed {
        (opus::Application::Audio, FEED_BITRATE)
    } else {
        (opus::Application::Voip, UP_BITRATE)
    };
    let mut enc = opus::Encoder::new(RATE, opus::Channels::Mono, app).expect("Opus encoder");
    enc.set_bitrate(opus::Bitrate::Bits(bitrate))
        .expect("bitrate");
    enc.set_inband_fec(true).expect("fec");
    enc.set_packet_loss_perc(UP_LOSS_PERC).expect("loss perc");
    enc.set_dtx(false).expect("dtx");
    let emitted = if feed {
        &shared.feed_emitted
    } else {
        &shared.emitted
    };
    let mut pcm = [0f32; FRAME];
    let mut pkt = [0u8; 1500];
    let mut next_burst = 0;
    for k in 0..(total / FRAME) as u64 {
        let deadline = d0 + Duration::from_millis(10 * k);
        sleep_until(deadline, SPIN_US);
        let late = Instant::now().saturating_duration_since(deadline);
        if late > Duration::from_millis(3) {
            eprintln!(
                "DIAG talker late t={:.3}s {}us feed={feed}",
                diag_t(),
                late.as_micros()
            );
        }
        if stop.load(Ordering::SeqCst) {
            return;
        }
        source.fill(&mut pcm);
        let n = match enc.encode_float(&pcm, &mut pkt) {
            Ok(n) => n,
            Err(_) => continue,
        };
        let start = k as usize * FRAME;
        let end = start + FRAME;
        // One of the first `onset_padding` frames from a burst's onset on.
        let pad_before = onset_padding > 0
            && plan.iter().any(|&(_, onset, _)| {
                let first = onset / FRAME * FRAME;
                start >= first && start < first + onset_padding * FRAME
            });
        while next_burst < plan.len() && plan[next_burst].2 <= end {
            emitted.lock().unwrap().push(plan[next_burst].0);
            next_burst += 1;
        }
        if frames
            .send(OutFrame {
                data: pkt[..n].to_vec(),
                rtp: rtp0 + k * FRAME as u64,
                feed,
                pad_before,
                queued: Instant::now(),
            })
            .is_err()
        {
            return;
        }
        waker.wake();
    }
}

/// xorshift64 step: the loss pattern is fixed per client.
fn next_rand(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

/// An SRTP packet carrying `pt` (not RTCP, STUN or DTLS).
fn is_rtp_with(pt: Option<Pt>, d: &[u8]) -> bool {
    let Some(pt) = pt else { return false };
    d.len() >= 12 && (128..=191).contains(&d[0]) && (d[1] & 0x7f) == *pt
}

/// One uplink's RTP numbering (the client writes RTP itself).
struct UpSeq {
    /// Extended sequence number of the next packet.
    seq: u64,
    /// RTP time of the last packet sent.
    last_time: Option<u32>,
}

impl UpSeq {
    fn new(seq: u64) -> Self {
        UpSeq {
            seq,
            last_time: None,
        }
    }
}

fn net_loop(
    mut rtc: Rtc,
    socket: UdpSocket,
    offered: Mid,
    feed_mid: Option<Mid>,
    shared: Arc<Shared>,
    frames: mpsc::Receiver<OutFrame>,
    waker_addr: SocketAddr,
) {
    realtime_thread();
    let local = socket.local_addr().expect("local addr");
    let (dgram_tx, dgrams) = mpsc::channel();
    {
        let socket = socket.try_clone().expect("clone the client socket");
        let shared = shared.clone();
        std::thread::Builder::new()
            .name(format!("tc-rx-{}", local.port()))
            .spawn(move || socket_reader(socket, shared, dgram_tx))
            .expect("socket reader thread");
    }
    let mut mid = offered;
    let mut pt: Option<Pt> = None;
    let mut feed_pt: Option<Pt> = None;
    let mut dec = opus::Decoder::new(RATE, opus::Channels::Stereo).expect("Opus decoder");
    let mut pcm = vec![0f32; 5760 * 2];
    let mut rng: u64 = 0x9E37_79B9_7F4A_7C15;
    let (mut voice_up, mut feed_up) = (UpSeq::new(1_000), UpSeq::new(30_000));
    'run: while !shared.stop.load(Ordering::SeqCst) {
        // 1. Queued uplink frames.
        while let Ok(f) = frames.try_recv() {
            if !shared.connected.load(Ordering::SeqCst) {
                continue;
            }
            let (m, slot, up) = match (f.feed, feed_mid) {
                (false, _) => (mid, &mut pt, &mut voice_up),
                (true, Some(fm)) => (fm, &mut feed_pt, &mut feed_up),
                (true, None) => continue,
            };
            if slot.is_none() {
                *slot = rtc.writer(m).and_then(|w| {
                    w.payload_params()
                        .find(|p| p.spec().codec == Codec::Opus)
                        .map(|p| p.pt())
                });
            }
            let Some(p) = *slot else { continue };
            let mut api = rtc.direct_api();
            let Some(stream) = api.stream_tx_by_mid(m, None) else {
                continue;
            };
            let now = Instant::now();
            let held = now.saturating_duration_since(f.queued);
            if held > Duration::from_millis(3) {
                eprintln!(
                    "DIAG net held uplink t={:.3}s {}us",
                    diag_t(),
                    held.as_micros()
                );
            }
            let time = f.rtp as u32;
            if f.pad_before {
                // Padding only: the next sequence number and, as Chrome does, the RTP time of the
                // packet sent before it on this uplink (a probe's first padding packet included);
                // only before the uplink's very first packet is it one frame before this frame.
                let prev = up.last_time.unwrap_or(time.wrapping_sub(FRAME as u32));
                stream.write_rtp(RtpWrite::new(p, up.seq.into(), prev, now, Vec::new()));
                up.seq += 1;
            }
            stream.write_rtp(RtpWrite::new(p, up.seq.into(), time, now, f.data));
            up.seq += 1;
            up.last_time = Some(time);
        }
        // 2. Output.
        let timeout = loop {
            match rtc.poll_output() {
                Ok(Output::Timeout(t)) => break t,
                Ok(Output::Transmit(t)) => {
                    if is_rtp_with(pt, &t.contents) {
                        let ppm = shared.loss_ppm.load(Ordering::Relaxed);
                        if ppm > 0 && next_rand(&mut rng) % 1_000_000 < ppm {
                            shared.dropped.fetch_add(1, Ordering::Relaxed);
                            continue;
                        }
                        shared.sent.fetch_add(1, Ordering::Relaxed);
                    }
                    let _ = socket.send_to(&t.contents, t.destination);
                }
                Ok(Output::Event(e)) => match e {
                    Event::Connected => shared.connected.store(true, Ordering::SeqCst),
                    Event::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                        break 'run;
                    }
                    Event::MediaAdded(m)
                        if m.kind == MediaKind::Audio && Some(m.mid) != feed_mid =>
                    {
                        mid = m.mid
                    }
                    Event::MediaData(d) => {
                        if d.data.is_empty() {
                            continue;
                        }
                        let rtp = d.time.numer();
                        let mut rx = shared.rx.lock().unwrap();
                        if let (Some(&(_, prev_at)), Some(last)) = (rx.frames.last(), rx.last_rtp) {
                            let dt = d.network_time.saturating_duration_since(prev_at);
                            if dt > Duration::from_millis(40) {
                                eprintln!(
                                    "DIAG downlink gap t={:.3}s {}ms rtp_step={}",
                                    diag_t(),
                                    dt.as_millis(),
                                    rtp.saturating_sub(last) / FRAME as u64
                                );
                            }
                        }
                        let gap = match rx.last_rtp {
                            None => 0,
                            Some(last) if rtp <= last => continue, // duplicate or reordered
                            Some(last) => ((rtp - last) / FRAME as u64).saturating_sub(1),
                        };
                        rx.last_rtp = Some(rtp);
                        rx.missing += gap;
                        if gap > 0 && gap <= MAX_GAP_FRAMES {
                            let prev = rx.frames.last().map_or(d.network_time, |f| f.1);
                            for g in 0..gap {
                                let n = dec
                                    .decode_float(&[], &mut pcm[..2 * FRAME], false)
                                    .unwrap_or(0);
                                push_frame(
                                    &mut rx,
                                    &pcm[..2 * n],
                                    prev + Duration::from_millis(10 * (g + 1)),
                                );
                            }
                        }
                        let n = dec.decode_float(&d.data, &mut pcm, false).unwrap_or(0);
                        push_frame(&mut rx, &pcm[..2 * n], d.network_time);
                    }
                    _ => {}
                },
                Err(_) => break 'run,
            }
        };
        // 3. Input or timeout.
        let now = Instant::now();
        let wait = timeout
            .saturating_duration_since(now)
            .min(Duration::from_millis(50));
        if wait.is_zero() {
            let _ = rtc.handle_input(Input::Timeout(now));
            continue;
        }
        match dgrams.recv_timeout(wait.max(Duration::from_millis(1))) {
            Ok(d) => {
                if d.source == waker_addr {
                    continue;
                }
                if let Ok(contents) = d.data.as_slice().try_into() {
                    let _ = rtc.handle_input(Input::Receive(
                        d.at,
                        Receive {
                            proto: Protocol::Udp,
                            source: d.source,
                            destination: local,
                            contents,
                        },
                    ));
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let _ = rtc.handle_input(Input::Timeout(Instant::now()));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break 'run,
        }
    }
    shared.connected.store(false, Ordering::SeqCst);
}

/// Appends the left channel of an interleaved stereo frame.
fn push_frame(rx: &mut Rx, stereo: &[f32], arrival: Instant) {
    if stereo.is_empty() {
        return;
    }
    let start = rx.samples.len();
    rx.samples
        .extend(stereo.as_chunks::<2>().0.iter().map(|lr| lr[0]));
    rx.frames.push((start, arrival));
}

/// Windows: 1 ms timer resolution for the process.
#[cfg(windows)]
fn hires_process() {
    // SAFETY: plain Win32 call with a constant argument.
    unsafe {
        windows_sys::Win32::Media::timeBeginPeriod(1);
    }
}
#[cfg(not(windows))]
fn hires_process() {}

/// Real-time scheduling for the calling (talker, network or socket-reader) thread, as the node's media thread gets it
/// (`connect-server` `media::clock`): Windows time-critical priority; macOS the Mach
/// time-constraint policy (an ordinary macOS thread's 10 ms sleep wakes tens of ms late, so the
/// talker would send its frames in bursts); elsewhere the default scheduler.
#[cfg(windows)]
fn realtime_thread() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
    };
    // SAFETY: the pseudo-handle of the calling thread is always valid.
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
    }
}
#[cfg(target_os = "macos")]
fn realtime_thread() {
    use mach2::thread_policy::{
        THREAD_TIME_CONSTRAINT_POLICY, THREAD_TIME_CONSTRAINT_POLICY_COUNT,
        thread_time_constraint_policy,
    };
    let mut tb = mach2::mach_time::mach_timebase_info { numer: 0, denom: 0 };
    // SAFETY: writes the timebase into `tb`, which outlives the call.
    let r = unsafe { mach2::mach_time::mach_timebase_info(&mut tb) };
    if r != 0 || tb.numer == 0 {
        eprintln!("talker thread: mach_timebase_info failed ({r}); default scheduling");
        return;
    }
    // Nanoseconds to Mach absolute time units: 10 ms period, at most 3 ms of CPU in it.
    let abs = |ns: u64| (ns * u64::from(tb.denom) / u64::from(tb.numer)) as u32;
    let mut policy = thread_time_constraint_policy {
        period: abs(10_000_000),
        computation: abs(3_000_000),
        constraint: abs(10_000_000),
        preemptible: 1,
    };
    // SAFETY: the calling thread's own port (`pthread_mach_thread_np` adds no reference) and a
    // policy struct of the size the flavor's count names, alive for the call.
    let r = unsafe {
        mach2::thread_policy::thread_policy_set(
            libc::pthread_mach_thread_np(libc::pthread_self()),
            THREAD_TIME_CONSTRAINT_POLICY,
            (&raw mut policy).cast(),
            THREAD_TIME_CONSTRAINT_POLICY_COUNT,
        )
    };
    if r != 0 {
        // As on Windows and in the node: keep going at default scheduling, say so.
        eprintln!(
            "talker thread: time-constraint policy refused (kern_return {r}); default scheduling"
        );
    }
}
#[cfg(not(any(windows, target_os = "macos")))]
fn realtime_thread() {}

/// Sleeps until an absolute deadline, spinning the last `spin_us`.
fn sleep_until(deadline: Instant, spin_us: u64) {
    let now = Instant::now();
    if deadline <= now {
        return;
    }
    let left = deadline - now;
    let spin = Duration::from_micros(spin_us);
    if left > spin {
        std::thread::sleep(left - spin);
    }
    while Instant::now() < deadline {
        std::hint::spin_loop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_stream_matches_make_probe() {
        let p = SignalParams {
            period_ms: 500.0,
            ..SignalParams::default()
        };
        let (want, _) = chirp::make_probe(&p, 10.0, RATE);
        let mut s = ProbeStream::new(p);
        let mut got = vec![0f32; want.len()];
        // Odd chunk sizes, so bursts straddle chunk edges.
        for c in got.chunks_mut(337) {
            s.fill(c);
        }
        assert_eq!(got, want);
    }

    #[test]
    fn rtp_filter() {
        let pt = Some(Pt::from(111));
        let mut rtp = [0u8; 20];
        rtp[0] = 0x80;
        rtp[1] = 111 | 0x80; // marker
        assert!(is_rtp_with(pt, &rtp));
        rtp[1] = 200; // RTCP sender report
        assert!(!is_rtp_with(pt, &rtp));
        assert!(!is_rtp_with(
            pt,
            &[0x00, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        )); // STUN
        assert!(!is_rtp_with(
            pt,
            &[22, 0xfe, 0xfd, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        )); // DTLS
        assert!(!is_rtp_with(None, &rtp));
    }
}
