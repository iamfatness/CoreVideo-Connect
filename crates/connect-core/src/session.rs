//! One join: the WSS control channel, the str0m peer on the real-time threads and the audio pipe
//! (plan Task 2, "Session" in Shared interfaces).
//!
//! [`Session::join`] takes the [`AudioPipe`] (owned by the client for its whole life, decision 16)
//! and gives it back on every error; [`Session::close`] gives it back too. Join order: `Hello` and
//! `Welcome` on the control channel, then ICE + DTLS on the media socket within
//! `MediaOptions::connect_window`. After that the session reports `Closed(WsClosed)` when the
//! control socket ends and `Closed(MediaLost)` when no downlink RTP arrived for 3 s (the node
//! streams every 10 ms even in silence: `connect-server` e2e `downlink_is_continuous_in_silence`),
//! each once; the threads run until [`Session::close`].
//!
//! Nothing here calls back into the app: server messages and closes go out on the `events`
//! channel, from the control runtime's thread or `cc-net`, never from the IO callbacks.

use std::io;
use std::net::UdpSocket;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use connect_proto::{ClientMsg, ErrorCode, MemberId, ServerMsg, SessionId, ShowView};
use futures_util::StreamExt;
use url::Url;

use crate::audio::{AudioPipe, Ear, JitterConfig, PlayoutSide, UplinkSide};
use crate::net::clock::NodeClock;
use crate::net::threads::{self, AudioCmd, CloseGate, NetJob, NetShared, TurnJob, Waker};
use crate::net::turn::{TurnTransport, TurnUrl};
use crate::net::{control, peer};

/// A TURN server from the join answer (`Placement.ice`, `services/connect/src/turn.ts`): URLs
/// for UDP, TCP and TLS, and a TURN REST credential. Its `Debug` never shows the credential.
#[derive(Clone, PartialEq, Eq)]
pub struct IceServer {
    pub urls: Vec<String>,
    pub username: String,
    pub credential: String,
}

impl std::fmt::Debug for IceServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IceServer")
            .field("urls", &self.urls)
            .finish_non_exhaustive()
    }
}

/// How media reaches the node: the nominated pair's local candidate (UniFFI: `ClientState::Live`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum MediaPath {
    Direct,
    RelayUdp,
    RelayTcp,
    RelayTls,
}

/// Every TURN URL of `ice`, resolved (IPv4 first; an unresolvable or unparsable one is skipped).
fn turn_jobs(ice: &[IceServer]) -> Vec<TurnJob> {
    use std::net::ToSocketAddrs;
    let mut jobs = Vec::new();
    for s in ice {
        for u in &s.urls {
            let Some(url) = TurnUrl::parse(u) else {
                continue;
            };
            let Ok(addrs) = (url.host.as_str(), url.port).to_socket_addrs() else {
                continue;
            };
            let addrs: Vec<_> = addrs.collect();
            let Some(server) = addrs
                .iter()
                .find(|a| a.is_ipv4())
                .or_else(|| addrs.first())
                .copied()
            else {
                continue;
            };
            jobs.push(TurnJob {
                url,
                server,
                user: s.username.clone(),
                pass: s.credential.clone(),
            });
        }
    }
    jobs
}

/// Test-only network conditions: `RelayOnly` offers no host candidate (TURN relays only);
/// `BlockUdp` drops every UDP send (direct and TURN over UDP); `BlockAll` sends nothing and opens
/// no TURN stream; `RelayOnlyLateUdpTurn` is `RelayOnly` with every UDP send to a TURN server
/// dropped for the first 1.2 s (a lost Allocate: the UDP relay comes up after the TCP one).
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TestNet {
    #[default]
    None,
    RelayOnly,
    RelayOnlyLateUdpTurn,
    BlockUdp,
    BlockAll,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MediaOptions {
    pub jitter: JitterConfig,
    /// Media must connect within this long after `Welcome` (10 s).
    pub connect_window: Duration,
    #[doc(hidden)]
    pub test: TestNet,
}

impl Default for MediaOptions {
    fn default() -> Self {
        Self {
            jitter: JitterConfig::DEFAULT,
            connect_window: Duration::from_secs(10),
            test: TestNet::None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum JoinError {
    /// The node answered `Hello` with an `Error`.
    Refused(ErrorCode),
    /// Media did not connect within the connect window.
    MediaTimeout,
    Network(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum SessionEvent {
    Msg(ServerMsg),
    Closed(CloseReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    WsClosed,
    MediaLost,
}

/// What `Welcome` said.
#[derive(Clone, Debug, PartialEq)]
pub struct Welcome {
    pub session: SessionId,
    pub member: MemberId,
    pub show: ShowView,
}

pub struct Session {
    welcome: Welcome,
    rt: Option<tokio::runtime::Runtime>,
    out: Option<tokio::sync::mpsc::UnboundedSender<ClientMsg>>,
    writer_done: std::sync::mpsc::Receiver<()>,
    shared: Arc<NetShared>,
    clock: Arc<Mutex<NodeClock>>,
    waker: Arc<Waker>,
    socket: UdpSocket,
    audio: Sender<AudioCmd>,
    sock_rx: Option<JoinHandle<()>>,
    net: Option<JoinHandle<()>>,
    uplink: Option<JoinHandle<UplinkSide>>,
    playout: Option<JoinHandle<PlayoutSide>>,
}

/// Starts a named thread; a thread the OS refuses is fatal (as `std::thread::spawn`).
fn spawn<T: Send + 'static>(name: &str, f: impl FnOnce() -> T + Send + 'static) -> JoinHandle<T> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(f)
        .unwrap_or_else(|e| panic!("start {name}: {e}"))
}

impl Session {
    /// Joins the node at `node_ws` with `token`. Blocks until media is connected, refused, or
    /// the connect window ran out; on any error the pipe comes back with it. Call it off any
    /// async runtime's worker threads (it runs its own small one).
    // The error hands the (large, by value) pipe back, as the shared interface fixes it.
    #[allow(clippy::result_large_err)]
    pub fn join(
        node_ws: &Url,
        token: &str,
        ice: &[IceServer],
        opts: &MediaOptions,
        mut pipe: AudioPipe,
        events: Sender<SessionEvent>,
    ) -> Result<Session, (JoinError, AudioPipe)> {
        control::install_crypto();
        connect_rt::hires_process();
        if let Err(e) = control::check_url(node_ws) {
            return Err((e, pipe));
        }
        pipe.reset();
        pipe.set_jitter(opts.jitter);

        let rt = match tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("cc-ctl")
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => return Err((JoinError::Network(format!("runtime: {e}")), pipe)),
        };
        // TURN servers resolve before the control handshake, so the connect window after
        // `Welcome` is all ICE.
        let turn = turn_jobs(ice);
        let tls = if turn.iter().any(|j| j.url.transport == TurnTransport::Tls) {
            control::tls().ok()
        } else {
            None
        };
        let host = !matches!(
            opts.test,
            TestNet::RelayOnly | TestNet::RelayOnlyLateUdpTurn
        );
        let mut peer = match peer::Peer::offer(control::is_loopback(node_ws), host) {
            Ok(p) => p,
            Err(e) => return Err((JoinError::Network(format!("media socket: {e}")), pipe)),
        };

        // Control: connect, Hello, Welcome (on the session's runtime; this thread waits).
        let (done_tx, done_rx) = channel();
        {
            let url = node_ws.clone();
            let token = token.to_owned();
            let offer = peer.offer.clone();
            rt.spawn(async move {
                let r = async {
                    let mut ws = control::connect(&url).await?;
                    let w = control::hello(&mut ws, &token, &offer).await?;
                    Ok::<_, JoinError>((ws, w))
                }
                .await;
                let _ = done_tx.send(r);
            });
        }
        let (ws, (welcome, answer)) = match done_rx.recv() {
            Ok(Ok(v)) => v,
            Ok(Err(e)) => return Err((e, pipe)),
            Err(_) => return Err((JoinError::Network("control task ended".into()), pipe)),
        };
        if let Err(e) = peer.accept(&answer) {
            return Err((JoinError::Network(e), pipe));
        }

        // Threads.
        let closed = Arc::new(CloseGate::new());
        let shared = Arc::new(NetShared::new(closed.clone()));
        shared
            .block_all
            .store(opts.test == TestNet::BlockAll, Ordering::Relaxed);
        shared.block_udp.store(
            matches!(opts.test, TestNet::BlockUdp | TestNet::BlockAll),
            Ordering::Relaxed,
        );
        if opts.test == TestNet::RelayOnlyLateUdpTurn {
            shared.udp_turn_quiet_ms.store(1200, Ordering::Relaxed);
        }
        let clock = Arc::new(Mutex::new(NodeClock::new()));
        let built = (|| -> io::Result<_> {
            let port = peer.socket.local_addr()?.port();
            let waker = Arc::new(Waker::new(port)?);
            let waker_addr = waker.addr()?;
            let rx_sock = peer.socket.try_clone()?;
            // Blocking, no timeout: `cc-sock-rx` is the socket's only reader.
            rx_sock.set_read_timeout(None)?;
            let keep_sock = peer.socket.try_clone()?;
            Ok((waker, waker_addr, rx_sock, keep_sock))
        })();
        let (waker, waker_addr, rx_sock, keep_sock) = match built {
            Ok(v) => v,
            Err(e) => return Err((JoinError::Network(format!("media socket: {e}")), pipe)),
        };
        let (in_tx, in_rx) = std::sync::mpsc::sync_channel(threads::NET_IN_BOUND);
        let (up_tx, up_rx) = channel();
        let (pk_tx, pk_rx) = channel();
        let (cmd_tx, cmd_rx) = channel();
        let (up, play) = pipe.split();

        let mut s = Session {
            welcome,
            rt: Some(rt),
            out: None,
            writer_done: channel().1,
            shared: shared.clone(),
            clock: clock.clone(),
            waker: waker.clone(),
            socket: keep_sock,
            audio: cmd_tx,
            sock_rx: None,
            net: None,
            uplink: None,
            playout: None,
        };
        let sh = shared.clone();
        let playout = spawn("cc-playout", move || {
            threads::playout(play, sh, pk_rx, cmd_rx)
        });
        let playout_thread = playout.thread().clone();
        s.playout = Some(playout);
        let (sh, w) = (shared.clone(), waker.clone());
        s.uplink = Some(spawn("cc-uplink", move || {
            threads::uplink(up, sh, up_tx, w)
        }));
        let (sh, in_tx2) = (shared.clone(), in_tx.clone());
        s.sock_rx = Some(spawn("cc-sock-rx", move || {
            threads::sock_rx(rx_sock, sh, in_tx2)
        }));
        let job = NetJob {
            rtc: peer.rtc,
            socket: peer.socket,
            mid: peer.mid,
            shared: shared.clone(),
            input: in_rx,
            input_tx: in_tx,
            turn,
            tls,
            frames: up_rx,
            packets: pk_tx,
            playout: playout_thread,
            waker_addr,
            events: events.clone(),
        };
        s.net = Some(spawn("cc-net", move || threads::net(job)));

        // Control tasks: the reader reads the whole time; the writer sends and pings.
        let (tx, rx) = ws.split();
        let (out_tx, out_rx) = tokio::sync::mpsc::unbounded_channel();
        let (wd_tx, wd_rx) = channel();
        if let Some(rt) = &s.rt {
            rt.spawn(control::reader(rx, events, clock, closed.clone()));
            rt.spawn(control::writer(tx, out_rx, wd_tx));
        }
        s.out = Some(out_tx);
        s.writer_done = wd_rx;

        // Media within the connect window.
        let deadline = Instant::now() + opts.connect_window;
        while !shared.connected.load(Ordering::Acquire) {
            if closed.closed_while_joining() {
                return Err((
                    JoinError::Network("control closed before media connected".into()),
                    s.shut_down(),
                ));
            }
            if Instant::now() >= deadline {
                return Err((JoinError::MediaTimeout, s.shut_down()));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        // From here a close is reported on `events`; one that came first fails the join.
        if !closed.go_live() {
            return Err((
                JoinError::Network("control closed before media connected".into()),
                s.shut_down(),
            ));
        }
        Ok(s)
    }

    pub fn welcome(&self) -> &Welcome {
        &self.welcome
    }

    /// Sends a control message (dropped once the control socket is gone).
    pub fn send(&self, m: ClientMsg) {
        if let Some(out) = &self.out {
            let _ = out.send(m);
        }
    }

    /// The local talk gate (spec 6, the first of the two): audio leaves only while on.
    pub fn set_tx(&self, on: bool) {
        self.shared.tx.store(on, Ordering::Release);
    }

    /// How media reaches the node (None before media flows).
    pub fn media_path(&self) -> Option<MediaPath> {
        match self.shared.path.load(Ordering::Relaxed) {
            threads::PATH_DIRECT => Some(MediaPath::Direct),
            threads::PATH_RELAY_UDP => Some(MediaPath::RelayUdp),
            threads::PATH_RELAY_TCP => Some(MediaPath::RelayTcp),
            threads::PATH_RELAY_TLS => Some(MediaPath::RelayTls),
            _ => None,
        }
    }

    pub fn set_ear(&self, ear: Ear) {
        let _ = self.audio.send(AudioCmd::Ear(ear));
    }

    pub fn ring(&self, on: bool) {
        let _ = self.audio.send(AudioCmd::Ring(on));
    }

    pub fn signal(&self) {
        let _ = self.audio.send(AudioCmd::Signal);
    }

    pub fn set_sidetone_db(&self, db: Option<f32>) {
        let _ = self.audio.send(AudioCmd::SidetoneDb(db));
    }

    /// Raises the playout's jitter floor to `min_ms` for the rest of the session (never lowers
    /// it): the route left a wired headset mid-session (Review Focus 2).
    pub fn raise_jitter_floor(&self, min_ms: u32) {
        let _ = self.audio.send(AudioCmd::RaiseJitterFloor(min_ms));
    }

    /// The playout's jitter floor now (ms).
    #[doc(hidden)]
    pub fn jitter_floor_ms(&self) -> u32 {
        self.shared.jitter_min_ms.load(Ordering::Relaxed)
    }

    /// The node clock as the pongs so far give it.
    pub fn node_clock(&self) -> NodeClock {
        self.clock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The media socket's read timeout (always none: a blocking reader thread reads it).
    #[doc(hidden)]
    pub fn socket_read_timeout(&self) -> io::Result<Option<Duration>> {
        self.socket.read_timeout()
    }

    /// Test only: drop this fraction of uplink RTP packets (seeded), after encryption.
    #[doc(hidden)]
    pub fn set_test_uplink_loss(&self, fraction: f64) {
        let ppm = (fraction.clamp(0.0, 1.0) * 1e6).round() as u64;
        self.shared.loss_ppm.store(ppm, Ordering::Relaxed);
    }

    /// Test only: (uplink RTP packets sent or dropped, dropped by the test loss).
    #[doc(hidden)]
    pub fn test_uplink_counts(&self) -> (u64, u64) {
        let d = self.shared.dropped.load(Ordering::Relaxed);
        (self.shared.sent.load(Ordering::Relaxed) + d, d)
    }

    /// Test only: drop every downlink frame from now on.
    #[doc(hidden)]
    pub fn set_test_drop_downlink(&self, on: bool) {
        self.shared.drop_downlink.store(on, Ordering::Relaxed);
    }

    /// Leaves: closes the control socket, stops the threads and returns the pipe. Blocks: up to
    /// 500 ms for the control socket's close to go out, then until the four threads have stopped
    /// (each wakes within 50 ms). Dropping a session does the same.
    pub fn close(mut self) -> AudioPipe {
        self.shut_down()
    }

    fn shut_down(&mut self) -> AudioPipe {
        // Our own close is not reported as a close.
        self.shared.closed.shut();
        self.shared.stop.store(true, Ordering::Release);
        self.shared.tx.store(false, Ordering::Release);
        // The writer closes the socket when its sender goes.
        if self.out.take().is_some() {
            let _ = self.writer_done.recv_timeout(Duration::from_millis(500));
        }
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
        self.waker.wake();
        for h in [self.sock_rx.take(), self.net.take()].into_iter().flatten() {
            let _ = h.join();
        }
        let up = self.uplink.take().map(|h| {
            h.thread().unpark();
            h.join()
                .unwrap_or_else(|_| unreachable!("cc-uplink catches its panics"))
        });
        let play = self.playout.take().map(|h| {
            h.thread().unpark();
            h.join()
                .unwrap_or_else(|_| unreachable!("cc-playout catches its panics"))
        });
        AudioPipe::from_sides(up.expect("cc-uplink ran"), play.expect("cc-playout ran"))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.uplink.is_some() || self.playout.is_some() || self.rt.is_some() {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = self.shut_down();
            }));
        }
    }
}
