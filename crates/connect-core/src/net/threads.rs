//! The session's real-time threads, as the test client runs them (merged PR #30), each at
//! real-time priority (`connect_rt::realtime_thread()` first):
//!
//! - `cc-sock-rx`: reads the media socket with a blocking `recv_from` and no timeout (Windows
//!   drops a datagram that arrives as a timed receive gives up) and hands each datagram,
//!   arrival-stamped, to `cc-net`.
//! - `cc-net`: owns the str0m `Rtc`; feeds it datagrams and timeouts, sends what it transmits,
//!   writes uplink frames, hands downlink frames to `cc-playout`, and reports `MediaLost` when no
//!   downlink RTP came for 3 s after connecting. Woken for uplink frames by a 1-byte datagram from
//!   a loopback waker socket (never a socket timeout).
//! - `cc-turn-tcp` / `cc-turn-tls`: one per TURN server reached over a stream; connects, then
//!   reads the stream with a blocking read (no timeout) and hands the raw bytes to `cc-net`, which
//!   owns the TLS connection and the TURN framing.
//! - `cc-turn-tx`: one per TURN stream; does the stream's blocking writes, so `cc-net` never
//!   blocks on a congested or stalled TURN server ([`StreamWriter`]).
//!
//! The channels into `cc-net` are bounded ([`NET_IN_BOUND`]): a reader that outruns it waits (the
//! socket's own buffer then drops), memory never grows.
//! - `cc-uplink`: unparked by the capture end per 10 ms frame; encodes it while tx is on.
//! - `cc-playout`: unparked by the render end after every callback and by `cc-net` per packet;
//!   feeds the jitter buffer and keeps the render ring filled.

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread::Thread;
use std::time::{Duration, Instant};

use str0m::format::Codec;
use str0m::media::{Frequency, MediaKind, MediaTime, Mid, Pt};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};

use super::peer::Dest;
use super::turn::{TurnAlloc, TurnTransport, TurnUrl};
use crate::audio::{Ear, FRAME, PlayoutSide, UpEncoder, UplinkSide};
use crate::session::{CloseReason, SessionEvent};

/// No downlink RTP for this long after connecting: media lost.
pub(crate) const MEDIA_LOST_AFTER: Duration = Duration::from_secs(3);
/// `cc-net` wakes at least this often (str0m timeouts, the media-lost check, stop).
const NET_TICK: Duration = Duration::from_millis(50);
/// `cc-uplink` and `cc-playout` re-check stop at least this often while nothing wakes them.
const IDLE_PARK: Duration = Duration::from_millis(20);
/// A TURN server over TCP or TLS must accept the connection within this long.
const TURN_CONNECT: Duration = Duration::from_secs(5);
/// Capacity of the channel into `cc-net` (datagrams and TURN stream events): about 3 s of a
/// session's traffic.
pub(crate) const NET_IN_BOUND: usize = 1024;
/// A TURN stream with more than this many bytes not yet written is congested: `cc-net` drops what
/// it would relay over it (before TLS, so the stream stays valid) until it drains. About 1 s of
/// relayed audio.
const MAX_INFLIGHT: usize = 16 * 1024;

/// The write side of a TURN stream, on its own thread (`cc-turn-tx`). [`StreamWriter::send`] never
/// blocks: bytes queue for the thread, which does the blocking writes in order.
pub(crate) struct StreamWriter {
    tx: Sender<Vec<u8>>,
    inflight: Arc<AtomicUsize>,
    dead: Arc<AtomicBool>,
    stream: TcpStream,
    /// The writer thread's handle, kept open as long as this lives (so a cancel never reaches a
    /// reused handle). Read only on Windows (CancelIoEx).
    #[cfg_attr(not(windows), allow(dead_code))]
    out: Arc<TcpStream>,
    /// Tests check the thread ended after `shutdown`.
    #[cfg_attr(not(test), allow(dead_code))]
    thread: std::thread::JoinHandle<()>,
}

impl StreamWriter {
    pub fn start(stream: TcpStream) -> std::io::Result<StreamWriter> {
        let out = Arc::new(stream.try_clone()?);
        let w = out.clone();
        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        let inflight = Arc::new(AtomicUsize::new(0));
        let dead = Arc::new(AtomicBool::new(false));
        let (fl, dd) = (inflight.clone(), dead.clone());
        let thread = std::thread::Builder::new()
            .name("cc-turn-tx".into())
            .spawn(move || {
                let _ = connect_rt::realtime_thread();
                while let Ok(bytes) = rx.recv() {
                    // Empty: the stop sentinel from `shutdown` (nothing else queues empty bytes).
                    if bytes.is_empty() {
                        return;
                    }
                    let n = bytes.len();
                    let ok = (&*w).write_all(&bytes).is_ok();
                    fl.fetch_sub(n, Ordering::AcqRel);
                    if !ok {
                        dd.store(true, Ordering::Release);
                        return;
                    }
                }
            })?;
        Ok(StreamWriter {
            tx,
            inflight,
            dead,
            stream,
            out,
            thread,
        })
    }

    /// Queues `bytes` for the stream; false once the stream has failed.
    pub fn send(&self, bytes: Vec<u8>) -> bool {
        if self.dead.load(Ordering::Acquire) || bytes.is_empty() {
            return false;
        }
        self.inflight.fetch_add(bytes.len(), Ordering::AcqRel);
        self.tx.send(bytes).is_ok()
    }

    /// More than [`MAX_INFLIGHT`] bytes wait to be written.
    pub fn congested(&self) -> bool {
        self.inflight.load(Ordering::Acquire) > MAX_INFLIGHT
    }

    /// Closes the stream both ways: the reader and the writer threads end (a write blocked on a
    /// peer that never reads fails; an idle writer wakes on the stop sentinel).
    pub fn shutdown(&self) {
        self.dead.store(true, Ordering::Release);
        let _ = self.stream.shutdown(Shutdown::Both);
        let _ = self.tx.send(Vec::new());
        // Windows does not fail a send already blocked when the socket is shut down: cancel it.
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawSocket;
            // SAFETY: the socket handle stays open while `self.out` lives; cancelling I/O on it
            // only fails the writer thread's pending send.
            unsafe {
                windows_sys::Win32::System::IO::CancelIoEx(
                    self.out.as_raw_socket() as windows_sys::Win32::Foundation::HANDLE,
                    std::ptr::null(),
                );
            }
        }
    }

    /// The `cc-turn-tx` thread has ended.
    #[cfg(test)]
    pub fn finished(&self) -> bool {
        self.thread.is_finished()
    }
}
/// After a receive error that is not a Windows ICMP reset, `cc-sock-rx` waits this long before
/// the next try: a defunct socket (iOS after a suspension, a dead interface) fails at once
/// forever, and a real-time thread must not spin on it. No media then arrives, and the 3 s
/// `MediaLost` rule reports it.
const RECV_BACKOFF: Duration = Duration::from_millis(20);

/// When a close may be reported on the caller's channel: only once `Session::join` has returned
/// `Ok`, and once. A close during the join fails the join instead; the session's own close is
/// never reported.
pub(crate) struct CloseGate {
    state: AtomicU8,
}

const JOINING: u8 = 0;
const LIVE: u8 = 1;
const CLOSED: u8 = 2;
const CLOSED_JOINING: u8 = 3;

impl CloseGate {
    pub fn new() -> Self {
        Self {
            state: AtomicU8::new(JOINING),
        }
    }

    /// A close happened (control socket ended, media lost). True: report it now.
    pub fn report(&self) -> bool {
        if self
            .state
            .compare_exchange(LIVE, CLOSED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            return true;
        }
        let _ = self.state.compare_exchange(
            JOINING,
            CLOSED_JOINING,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        false
    }

    /// The join is about to return `Ok`; false when something closed first.
    pub fn go_live(&self) -> bool {
        self.state
            .compare_exchange(JOINING, LIVE, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    pub fn closed_while_joining(&self) -> bool {
        self.state.load(Ordering::Acquire) == CLOSED_JOINING
    }

    /// The session closes itself: nothing more is reported.
    pub fn shut(&self) {
        self.state.store(CLOSED, Ordering::Release);
    }
}

/// State shared by the session and its threads.
pub(crate) struct NetShared {
    pub stop: AtomicBool,
    pub connected: AtomicBool,
    /// Whether a close may be reported; shared with the control reader.
    pub closed: Arc<CloseGate>,
    pub tx: AtomicBool,
    /// Test only: uplink RTP drop probability, parts per million.
    pub loss_ppm: AtomicU64,
    pub sent: AtomicU64,
    pub dropped: AtomicU64,
    /// Test only: drop every downlink frame (as if the downlink stopped).
    pub drop_downlink: AtomicBool,
    /// Test only: send nothing at all (every transmit dropped, no TURN stream opened).
    pub block_all: AtomicBool,
    /// Test only: drop every UDP send (direct and TURN over UDP).
    pub block_udp: AtomicBool,
    /// Test only: drop UDP sends to TURN servers for this long after `cc-net` starts (ms).
    pub udp_turn_quiet_ms: AtomicU64,
    /// Datagrams not relayed because their TURN stream was congested.
    pub turn_dropped: AtomicU64,
    /// The media path in use ([`PATH_NONE`] until media flows): see `Session::media_path`.
    pub path: AtomicU8,
    /// The playout's jitter floor now (ms), as `cc-playout` last set it.
    pub jitter_min_ms: AtomicU32,
}

pub(crate) const PATH_NONE: u8 = 0;
pub(crate) const PATH_DIRECT: u8 = 1;
pub(crate) const PATH_RELAY_UDP: u8 = 2;
pub(crate) const PATH_RELAY_TCP: u8 = 3;
pub(crate) const PATH_RELAY_TLS: u8 = 4;

impl NetShared {
    pub fn new(closed: Arc<CloseGate>) -> Self {
        Self {
            stop: AtomicBool::new(false),
            connected: AtomicBool::new(false),
            closed,
            tx: AtomicBool::new(false),
            loss_ppm: AtomicU64::new(0),
            sent: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            drop_downlink: AtomicBool::new(false),
            block_all: AtomicBool::new(false),
            block_udp: AtomicBool::new(false),
            udp_turn_quiet_ms: AtomicU64::new(0),
            turn_dropped: AtomicU64::new(0),
            path: AtomicU8::new(PATH_NONE),
            jitter_min_ms: AtomicU32::new(0),
        }
    }
}

/// Wakes `cc-net` (through `cc-sock-rx`) with a 1-byte datagram from its own loopback socket.
pub(crate) struct Waker {
    sock: UdpSocket,
    target: SocketAddr,
}

impl Waker {
    pub fn new(media_port: u16) -> std::io::Result<Waker> {
        let sock = UdpSocket::bind(SocketAddr::from(([127, 0, 0, 1], 0)))?;
        Ok(Waker {
            sock,
            target: SocketAddr::from(([127, 0, 0, 1], media_port)),
        })
    }

    pub fn addr(&self) -> std::io::Result<SocketAddr> {
        self.sock.local_addr()
    }

    pub fn wake(&self) {
        let _ = self.sock.send_to(&[0u8], self.target);
    }
}

pub(crate) struct Datagram {
    at: Instant,
    source: SocketAddr,
    data: Vec<u8>,
}

/// What wakes `cc-net`: a datagram off the media socket, or a TURN stream's news.
pub(crate) enum NetIn {
    Dgram(Datagram),
    StreamUp {
        id: usize,
        stream: TcpStream,
        local: SocketAddr,
    },
    StreamData {
        id: usize,
        data: Vec<u8>,
    },
    StreamDown {
        id: usize,
    },
}

/// One TURN server from the join answer, resolved. No `Debug`: it holds the credential.
pub(crate) struct TurnJob {
    pub url: TurnUrl,
    pub server: SocketAddr,
    pub user: String,
    pub pass: String,
}

/// One encoded uplink frame.
pub(crate) struct UpFrame {
    data: Vec<u8>,
    rtp: u64,
}

/// One downlink frame for the jitter buffer.
pub(crate) struct DownPacket {
    seq: u16,
    ts: u32,
    data: Vec<u8>,
}

/// What the session asks of the playout thread.
pub(crate) enum AudioCmd {
    Ear(Ear),
    Ring(bool),
    Signal,
    SidetoneDb(Option<f32>),
    /// Raise the jitter floor to this many ms (never lowers it): the route left a wired headset.
    RaiseJitterFloor(u32),
}

/// The media socket as `cc-sock-rx` reads it (a trait so a test can make it fail).
pub(crate) trait RecvSocket: Send {
    fn recv(&self, buf: &mut [u8]) -> std::io::Result<(usize, SocketAddr)>;
}

impl RecvSocket for UdpSocket {
    fn recv(&self, buf: &mut [u8]) -> std::io::Result<(usize, SocketAddr)> {
        self.recv_from(buf)
    }
}

/// A receive error that loses nothing and needs no pause: on Windows, the ICMP reset a socket
/// reports after one of its own datagrams was refused.
fn harmless(e: &std::io::Error) -> bool {
    cfg!(windows) && e.kind() == std::io::ErrorKind::ConnectionReset
}

/// The socket must be blocking with no read timeout (the session sets that up).
pub(crate) fn sock_rx(socket: impl RecvSocket, shared: Arc<NetShared>, out: SyncSender<NetIn>) {
    let _ = connect_rt::realtime_thread();
    let mut buf = vec![0u8; 2048];
    while !shared.stop.load(Ordering::Acquire) {
        match socket.recv(&mut buf) {
            Ok((n, source)) => {
                let d = Datagram {
                    at: Instant::now(),
                    source,
                    data: buf[..n].to_vec(),
                };
                if out.send(NetIn::Dgram(d)).is_err() {
                    return;
                }
            }
            Err(e) if harmless(&e) => continue,
            Err(_) => std::thread::sleep(RECV_BACKOFF),
        }
    }
}

/// `cc-turn-tcp` / `cc-turn-tls`: connects to TURN server `id` and reads its stream until it
/// closes (or `cc-net` shuts it down on exit). Never holds the credential.
pub(crate) fn turn_stream(id: usize, server: SocketAddr, out: SyncSender<NetIn>) {
    let _ = connect_rt::realtime_thread();
    let stream = match TcpStream::connect_timeout(&server, TURN_CONNECT) {
        Ok(s) => s,
        Err(_) => {
            let _ = out.send(NetIn::StreamDown { id });
            return;
        }
    };
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(None);
    let (Ok(local), Ok(writer)) = (stream.local_addr(), stream.try_clone()) else {
        let _ = out.send(NetIn::StreamDown { id });
        return;
    };
    if out
        .send(NetIn::StreamUp {
            id,
            stream: writer,
            local,
        })
        .is_err()
    {
        // `cc-net` is gone: close the stream rather than leave it open.
        let _ = stream.shutdown(Shutdown::Both);
        return;
    }
    let mut reader = stream;
    let mut buf = vec![0u8; 4096];
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => {
                let _ = out.send(NetIn::StreamDown { id });
                return;
            }
            Ok(n) => {
                if out
                    .send(NetIn::StreamData {
                        id,
                        data: buf[..n].to_vec(),
                    })
                    .is_err()
                {
                    return;
                }
            }
        }
    }
}

/// One TURN server's allocation as `cc-net` runs it.
struct Relay {
    job: TurnJob,
    alloc: Option<TurnAlloc>,
    /// Local address the allocation was asked from (the relayed candidate's base).
    local: Option<SocketAddr>,
    writer: Option<StreamWriter>,
    candidate: bool,
    /// When `cc-net` set this relay up.
    started: Instant,
    /// When the allocation first had a relayed address.
    ready_since: Option<Instant>,
    /// It will never produce a candidate (could not start, its stream went down).
    dead: bool,
}

/// How long after `cc-net` starts a ready relayed candidate may wait for the relays listed before
/// it. One deadline for all relays (holds never stack): on a network that silently drops UDP the
/// UDP Allocate is not `failed` for ~39 s, so TCP and TLS relays cost the join this once, at most.
const RELAY_HOLD: Duration = Duration::from_secs(2);

/// One relay as the candidate order sees it.
#[derive(Clone, Copy, Debug, Default)]
struct RelayGate {
    ready_since: Option<Instant>,
    added: bool,
    dead: bool,
}

/// Which ready relays to hand str0m now, in order, and when to look again.
///
/// The Worker lists TURN URLs in preference order (UDP, TCP, TLS 5349, TLS 443), and str0m ranks
/// relayed candidates by the order they are added (the first gets the highest local preference).
/// So a relay is added only once every relay before it has been added or is dead, or from
/// `start` + [`RELAY_HOLD`] on: a UDP Allocate that lost one packet still outranks TCP and TLS, and
/// relays whose servers never answer delay the others by at most the hold, counted once from start.
fn relays_to_add(g: &[RelayGate], start: Instant, now: Instant) -> (Vec<usize>, Option<Instant>) {
    let until = start + RELAY_HOLD;
    let mut add = Vec::new();
    let mut wake: Option<Instant> = None;
    let mut ahead_settled = true;
    for (i, r) in g.iter().enumerate() {
        let settled = if r.added || r.dead {
            true
        } else if r.ready_since.is_some() {
            if ahead_settled || now >= until {
                add.push(i);
                true
            } else {
                wake = Some(wake.map_or(until, |w| w.min(until)));
                false
            }
        } else {
            false
        };
        ahead_settled &= settled;
    }
    (add, wake)
}

impl Relay {
    /// Sends what the allocation queued for its server.
    fn flush(&mut self, socket: &UdpSocket, shared: &NetShared) {
        let Some(a) = &mut self.alloc else { return };
        while let Some(bytes) = a.poll_out() {
            if shared.block_all.load(Ordering::Relaxed) {
                continue;
            }
            match &self.writer {
                Some(w) => {
                    if !w.send(bytes) {
                        a.stream_closed();
                        self.writer = None;
                        return;
                    }
                }
                None if a.transport() == TurnTransport::Udp
                    && !shared.block_udp.load(Ordering::Relaxed)
                    && self.started.elapsed()
                        >= Duration::from_millis(
                            shared.udp_turn_quiet_ms.load(Ordering::Relaxed),
                        ) =>
                {
                    let _ = socket.send_to(&bytes, a.server());
                }
                None => {}
            }
        }
    }

    /// Over a stream whose writes have backed up: relay nothing more until it drains.
    fn congested(&self) -> bool {
        self.writer.as_ref().is_some_and(StreamWriter::congested)
    }

    fn path(&self) -> u8 {
        match self.job.url.transport {
            TurnTransport::Udp => PATH_RELAY_UDP,
            TurnTransport::Tcp => PATH_RELAY_TCP,
            TurnTransport::Tls => PATH_RELAY_TLS,
        }
    }
}

/// A DTLS record (RFC 7983: first byte 20..=63).
fn is_dtls(d: &[u8]) -> bool {
    d.first().is_some_and(|b| (20..=63).contains(b))
}

/// RTP or RTCP (first byte 0b10xxxxxx), not STUN or DTLS.
fn is_media(d: &[u8]) -> bool {
    d.len() >= 12 && (128..=191).contains(&d[0])
}

/// Hands peer datagrams the relay delivered to str0m, as received on the relayed address.
fn deliver(rtc: &mut Rtc, relayed: Option<SocketAddr>, peer: Vec<(SocketAddr, Vec<u8>)>) {
    let Some(relayed) = relayed else { return };
    let now = Instant::now();
    for (source, data) in peer {
        if let Ok(contents) = data.as_slice().try_into() {
            let _ = rtc.handle_input(Input::Receive(
                now,
                Receive {
                    proto: Protocol::Udp,
                    source,
                    destination: relayed,
                    contents,
                },
            ));
        }
    }
}

/// xorshift64 step: the test loss pattern is fixed per session.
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

pub(crate) struct NetJob {
    pub rtc: Rtc,
    pub socket: UdpSocket,
    pub mid: Mid,
    pub shared: Arc<NetShared>,
    pub input: Receiver<NetIn>,
    /// For the TURN stream threads `cc-net` starts.
    pub input_tx: SyncSender<NetIn>,
    pub turn: Vec<TurnJob>,
    /// TLS for TURN over TLS (the session's config).
    pub tls: Option<Arc<rustls::ClientConfig>>,
    pub frames: Receiver<UpFrame>,
    pub packets: Sender<DownPacket>,
    pub playout: Thread,
    pub waker_addr: SocketAddr,
    pub events: Sender<SessionEvent>,
}

pub(crate) fn net(job: NetJob) {
    let NetJob {
        mut rtc,
        socket,
        mut mid,
        shared,
        input,
        input_tx,
        turn,
        tls,
        frames,
        packets,
        playout,
        waker_addr,
        events,
    } = job;
    let _ = connect_rt::realtime_thread();
    let port = socket.local_addr().map(|a| a.port()).unwrap_or(0);
    let mut dest = Dest::new(port);
    let mut pt: Option<Pt> = None;
    let mut rng: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut last_media: Option<Instant> = None;
    // Path of the last DTLS record sent (the handshake runs on the nominated pair).
    let mut dtls_path = PATH_NONE;
    // TURN: UDP allocations start now from the media socket; stream ones when connected.
    let block_all = shared.block_all.load(Ordering::Relaxed);
    let net_start = Instant::now();
    let mut relays: Vec<Relay> = turn
        .into_iter()
        .map(|job| Relay {
            job,
            alloc: None,
            local: None,
            writer: None,
            candidate: false,
            started: Instant::now(),
            ready_since: None,
            dead: false,
        })
        .collect();
    for (id, r) in relays.iter_mut().enumerate() {
        match r.job.url.transport {
            TurnTransport::Udp => {
                let local = dest.for_source(r.job.server);
                r.alloc = TurnAlloc::start(
                    &r.job.url,
                    r.job.server,
                    local,
                    &r.job.user,
                    &r.job.pass,
                    None,
                    Instant::now(),
                )
                .ok();
                r.dead = r.alloc.is_none();
                r.local = Some(local);
                r.flush(&socket, &shared);
            }
            TurnTransport::Tcp | TurnTransport::Tls if !block_all => {
                let name = if r.job.url.transport == TurnTransport::Tls {
                    "cc-turn-tls"
                } else {
                    "cc-turn-tcp"
                };
                let (server, out) = (r.job.server, input_tx.clone());
                // Detached: it ends when its stream closes or `cc-net` shuts it down.
                let _ = std::thread::Builder::new()
                    .name(name.into())
                    .spawn(move || turn_stream(id, server, out));
            }
            _ => {}
        }
    }
    drop(input_tx);
    let lost = |shared: &NetShared| {
        if shared.closed.report() {
            let _ = events.send(SessionEvent::Closed(CloseReason::MediaLost));
        }
    };
    'run: while !shared.stop.load(Ordering::Acquire) {
        // 1. Uplink frames.
        while let Ok(f) = frames.try_recv() {
            if !shared.connected.load(Ordering::Acquire) {
                continue;
            }
            if pt.is_none() {
                pt = rtc.writer(mid).and_then(|w| {
                    w.payload_params()
                        .find(|p| p.spec().codec == Codec::Opus)
                        .map(|p| p.pt())
                });
            }
            let (Some(p), Some(w)) = (pt, rtc.writer(mid)) else {
                continue;
            };
            let time = MediaTime::new(f.rtp, Frequency::FORTY_EIGHT_KHZ);
            let _ = w.write(p, Instant::now(), time, f.data);
        }
        // 2. Output.
        let timeout = loop {
            match rtc.poll_output() {
                Ok(Output::Timeout(t)) => break t,
                Ok(Output::Transmit(t)) => {
                    if shared.block_all.load(Ordering::Relaxed) {
                        continue;
                    }
                    if is_rtp_with(pt, &t.contents) {
                        let ppm = shared.loss_ppm.load(Ordering::Relaxed);
                        if ppm > 0 && next_rand(&mut rng) % 1_000_000 < ppm {
                            shared.dropped.fetch_add(1, Ordering::Relaxed);
                            continue;
                        }
                        shared.sent.fetch_add(1, Ordering::Relaxed);
                    }
                    let media = is_media(&t.contents) && shared.connected.load(Ordering::Relaxed);
                    let dtls = is_dtls(&t.contents);
                    let relay = relays
                        .iter_mut()
                        .find(|r| r.alloc.as_ref().and_then(TurnAlloc::relayed) == Some(t.source));
                    match relay {
                        Some(r) => {
                            if media {
                                shared.path.store(r.path(), Ordering::Relaxed);
                            }
                            if dtls {
                                dtls_path = r.path();
                            }
                            if r.congested() {
                                shared.turn_dropped.fetch_add(1, Ordering::Relaxed);
                            } else if let Some(a) = &mut r.alloc {
                                a.wrap(t.destination, &t.contents, Instant::now());
                            }
                            r.flush(&socket, &shared);
                        }
                        None => {
                            if media {
                                shared.path.store(PATH_DIRECT, Ordering::Relaxed);
                            }
                            if dtls {
                                dtls_path = PATH_DIRECT;
                            }
                            if !shared.block_udp.load(Ordering::Relaxed) {
                                let _ = socket.send_to(&t.contents, t.destination);
                            }
                        }
                    }
                }
                Ok(Output::Event(e)) => match e {
                    Event::Connected => {
                        // DTLS ran over the nominated pair: that is the path until media says
                        // otherwise (a session that never talks sends little else).
                        if shared.path.load(Ordering::Relaxed) == PATH_NONE {
                            shared.path.store(dtls_path, Ordering::Relaxed);
                        }
                        last_media = Some(Instant::now());
                        shared.connected.store(true, Ordering::Release);
                    }
                    Event::MediaAdded(m) if m.kind == MediaKind::Audio => mid = m.mid,
                    Event::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                        // No more media: the 3 s rule reports it (below).
                    }
                    Event::MediaData(d) => {
                        if shared.drop_downlink.load(Ordering::Relaxed) || d.data.is_empty() {
                            continue;
                        }
                        last_media = Some(Instant::now());
                        let seq = d.seq_range.start().as_u16();
                        let ts = d.time.numer() as u32;
                        if packets
                            .send(DownPacket {
                                seq,
                                ts,
                                data: d.data.to_vec(),
                            })
                            .is_err()
                        {
                            break 'run;
                        }
                        playout.unpark();
                    }
                    _ => {}
                },
                Err(_) => break 'run,
            }
        };
        if let Some(at) = last_media
            && shared.connected.load(Ordering::Acquire)
            && at.elapsed() >= MEDIA_LOST_AFTER
        {
            lost(&shared);
        }
        // 3. TURN: timers, new relayed candidates, queued sends.
        let now = Instant::now();
        let mut next = timeout;
        for r in &mut relays {
            let Some(a) = &mut r.alloc else { continue };
            if a.poll_timeout(now) <= now {
                a.handle_timeout(now);
            }
            next = next.min(a.poll_timeout(now));
            if a.failed() && !r.candidate {
                r.dead = true;
            }
            if r.ready_since.is_none() && a.relayed().is_some() && r.local.is_some() {
                r.ready_since = Some(now);
            }
            r.flush(&socket, &shared);
        }
        // Relayed candidates in the Worker's preference order (`relays_to_add`).
        let gates: Vec<RelayGate> = relays
            .iter()
            .map(|r| RelayGate {
                ready_since: r.ready_since,
                added: r.candidate,
                dead: r.dead,
            })
            .collect();
        let (add, wake) = relays_to_add(&gates, net_start, now);
        if let Some(w) = wake {
            next = next.min(w);
        }
        for i in add {
            let r = &mut relays[i];
            r.candidate = true;
            if let (Some(relayed), Some(local)) =
                (r.alloc.as_ref().and_then(TurnAlloc::relayed), r.local)
                && let Ok(c) = Candidate::relayed(relayed, local, "udp")
            {
                rtc.add_local_candidate(c);
            }
        }
        // 4. Input or timeout.
        let now = Instant::now();
        let wait = next.saturating_duration_since(now).min(NET_TICK);
        if wait.is_zero() {
            let _ = rtc.handle_input(Input::Timeout(now));
            continue;
        }
        match input.recv_timeout(wait.max(Duration::from_millis(1))) {
            Ok(NetIn::Dgram(d)) => {
                if d.source == waker_addr {
                    continue;
                }
                // From a TURN server over UDP: unwrap the relayed datagrams.
                if let Some(r) = relays.iter_mut().find(|r| {
                    r.job.url.transport == TurnTransport::Udp
                        && r.alloc.as_ref().is_some_and(|a| a.server() == d.source)
                }) {
                    if let Some(a) = &mut r.alloc {
                        let peer = a.unwrap(&d.data, d.at);
                        let relayed = a.relayed();
                        deliver(&mut rtc, relayed, peer);
                    }
                    r.flush(&socket, &shared);
                    continue;
                }
                if let Ok(contents) = d.data.as_slice().try_into() {
                    let _ = rtc.handle_input(Input::Receive(
                        d.at,
                        Receive {
                            proto: Protocol::Udp,
                            source: d.source,
                            destination: dest.for_source(d.source),
                            contents,
                        },
                    ));
                }
            }
            Ok(NetIn::StreamUp { id, stream, local }) => {
                if let Some(r) = relays.get_mut(id) {
                    let tls = (r.job.url.transport == TurnTransport::Tls)
                        .then(|| tls.clone())
                        .flatten();
                    r.alloc = TurnAlloc::start(
                        &r.job.url,
                        r.job.server,
                        local,
                        &r.job.user,
                        &r.job.pass,
                        tls,
                        Instant::now(),
                    )
                    .ok();
                    r.dead = r.alloc.is_none();
                    r.local = Some(local);
                    match StreamWriter::start(stream) {
                        Ok(w) => r.writer = Some(w),
                        Err(_) => {
                            if let Some(a) = &mut r.alloc {
                                a.stream_closed();
                            }
                        }
                    }
                    r.flush(&socket, &shared);
                }
            }
            Ok(NetIn::StreamData { id, data }) => {
                if let Some(r) = relays.get_mut(id) {
                    if let Some(a) = &mut r.alloc {
                        let peer = a.unwrap(&data, Instant::now());
                        let relayed = a.relayed();
                        deliver(&mut rtc, relayed, peer);
                    }
                    r.flush(&socket, &shared);
                }
            }
            Ok(NetIn::StreamDown { id }) => {
                if let Some(r) = relays.get_mut(id) {
                    r.dead = true;
                    if let Some(a) = &mut r.alloc {
                        a.stream_closed();
                    }
                    if let Some(w) = r.writer.take() {
                        w.shutdown();
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                let _ = rtc.handle_input(Input::Timeout(Instant::now()));
            }
            Err(RecvTimeoutError::Disconnected) => break 'run,
        }
    }
    // End the TURN stream readers and writers.
    for r in &relays {
        if let Some(w) = &r.writer {
            w.shutdown();
        }
    }
    // The peer failed while the session still runs: media is lost.
    if !shared.stop.load(Ordering::Acquire) && shared.connected.load(Ordering::Acquire) {
        lost(&shared);
    }
}

pub(crate) fn uplink(
    mut up: UplinkSide,
    shared: Arc<NetShared>,
    frames: Sender<UpFrame>,
    waker: Arc<Waker>,
) -> UplinkSide {
    let _ = connect_rt::realtime_thread();
    up.register(Some(std::thread::current()));
    // A panic in the loop must not lose the pipe: the side comes back and a fault is counted.
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        uplink_loop(&mut up, &shared, &frames, &waker)
    }))
    .is_err()
    {
        up.note_fault();
    }
    up.register(None);
    up
}

fn uplink_loop(up: &mut UplinkSide, shared: &NetShared, frames: &Sender<UpFrame>, waker: &Waker) {
    let mut enc = UpEncoder::new();
    let mut out = [0u8; 1500];
    // RTP time follows the capture clock: every captured frame advances it, sent or not.
    let mut k: u64 = 0;
    while !shared.stop.load(Ordering::Acquire) {
        while let Some(f) = up.take_frame() {
            k += 1;
            // Probe mode first: leaving it turns tx off before the mic is back (Release), so a
            // mic frame seen as sendable here always sees that tx (Acquire).
            if !up.sendable(&f)
                || !shared.tx.load(Ordering::Acquire)
                || !shared.connected.load(Ordering::Acquire)
            {
                continue;
            }
            let n = enc.encode(&f.pcm, &mut out);
            if n == 0 {
                continue;
            }
            if frames
                .send(UpFrame {
                    data: out[..n].to_vec(),
                    rtp: k * FRAME as u64,
                })
                .is_err()
            {
                return;
            }
            waker.wake();
        }
        std::thread::park_timeout(IDLE_PARK);
    }
}

pub(crate) fn playout(
    mut play: PlayoutSide,
    shared: Arc<NetShared>,
    packets: Receiver<DownPacket>,
    cmds: Receiver<AudioCmd>,
) -> PlayoutSide {
    let _ = connect_rt::realtime_thread();
    play.register(Some(std::thread::current()));
    shared
        .jitter_min_ms
        .store(play.playout().jitter().config().min_ms, Ordering::Relaxed);
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        playout_loop(&mut play, &shared, &packets, &cmds)
    }))
    .is_err()
    {
        play.note_fault();
    }
    play.register(None);
    play
}

fn playout_loop(
    play: &mut PlayoutSide,
    shared: &NetShared,
    packets: &Receiver<DownPacket>,
    cmds: &Receiver<AudioCmd>,
) {
    while !shared.stop.load(Ordering::Acquire) {
        while let Ok(c) = cmds.try_recv() {
            match c {
                AudioCmd::Ear(e) => play.set_ear(e),
                AudioCmd::Ring(on) => play.ring(on),
                AudioCmd::Signal => play.signal(),
                AudioCmd::SidetoneDb(db) => play.set_sidetone_db(db),
                AudioCmd::RaiseJitterFloor(ms) => {
                    let min = play.raise_jitter_floor(ms);
                    shared.jitter_min_ms.store(min, Ordering::Relaxed);
                }
            }
        }
        while let Ok(p) = packets.try_recv() {
            play.push_packet(p.seq, p.ts, &p.data);
        }
        play.fill();
        std::thread::park_timeout(IDLE_PARK);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate(ready: Option<Instant>, added: bool, dead: bool) -> RelayGate {
        RelayGate {
            ready_since: ready,
            added,
            dead,
        }
    }

    #[test]
    fn relayed_candidates_follow_the_worker_url_order() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let add = |g: &[RelayGate], now| relays_to_add(g, t0, now);
        // UDP still allocating, TCP and TLS ready: nothing yet; look again at start + hold.
        let g = [
            gate(None, false, false),
            gate(Some(ms(50)), false, false),
            gate(Some(ms(60)), false, false),
        ];
        assert_eq!(add(&g, ms(100)), (vec![], Some(ms(2000))));
        // UDP comes up a packet late: UDP first, then TCP and TLS, in one pass.
        let g = [
            gate(Some(ms(1500)), false, false),
            gate(Some(ms(50)), false, false),
            gate(Some(ms(60)), false, false),
        ];
        assert_eq!(add(&g, ms(1500)).0, vec![0, 1, 2]);
        // UDP dead (its server refused): TCP goes at once.
        let g = [gate(None, false, true), gate(Some(ms(50)), false, false)];
        assert_eq!(add(&g, ms(50)).0, vec![1]);
        // UDP silently dropped (never fails in time): at start + hold every ready relay goes at
        // once, in order. Holds never stack: TLS 443 does not wait a second hold after TCP's.
        let g = [
            gate(None, false, false),
            gate(Some(ms(50)), false, false),
            gate(Some(ms(60)), false, false),
            gate(Some(ms(400)), false, false),
        ];
        assert_eq!(add(&g, ms(2000)).0, vec![1, 2, 3]);
        // A relay ready only after the deadline goes as soon as it is ready.
        let g = [
            gate(None, false, false),
            gate(Some(ms(50)), true, false),
            gate(Some(ms(2500)), false, false),
        ];
        assert_eq!(add(&g, ms(2500)), (vec![2], None));
        // Already added relays are never added again; the last relay goes once all ahead settled.
        let g = [
            gate(Some(ms(10)), true, false),
            gate(None, false, true),
            gate(None, false, true),
            gate(Some(ms(900)), false, false),
        ];
        assert_eq!(add(&g, ms(900)), (vec![3], None));
        assert_eq!(
            add(&[gate(Some(ms(10)), true, false)], ms(20)),
            (vec![], None)
        );
    }
    use std::sync::atomic::AtomicUsize;

    /// A socket that fails every receive (a defunct socket after an iOS suspension, a dead
    /// interface).
    struct Failing {
        calls: Arc<AtomicUsize>,
        kind: std::io::ErrorKind,
    }

    impl RecvSocket for Failing {
        fn recv(&self, _buf: &mut [u8]) -> std::io::Result<(usize, SocketAddr)> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            Err(std::io::Error::from(self.kind))
        }
    }

    #[test]
    fn failing_socket_backs_off_instead_of_spinning() {
        let calls = Arc::new(AtomicUsize::new(0));
        let shared = Arc::new(NetShared::new(Arc::new(CloseGate::new())));
        let (tx, _rx) = std::sync::mpsc::sync_channel(NET_IN_BOUND);
        let sock = Failing {
            calls: calls.clone(),
            kind: std::io::ErrorKind::NetworkDown,
        };
        let sh = shared.clone();
        let t = std::thread::spawn(move || sock_rx(sock, sh, tx));
        std::thread::sleep(Duration::from_millis(300));
        shared.stop.store(true, Ordering::Release);
        t.join().unwrap();
        let n = calls.load(Ordering::Relaxed);
        // One try per RECV_BACKOFF (20 ms): about 15 in 300 ms, never a spin.
        assert!(n <= 30, "{n} receives in 300 ms on a dead socket");
        assert!(n >= 2, "{n}: it keeps trying");
    }

    /// A TURN server that accepts and never reads: the stream backs up. Writing to it must never
    /// block the caller (`cc-net`); it reports congestion instead, and shutdown frees the writer.
    #[test]
    fn stalled_stream_never_blocks_the_writer_caller() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let held = std::thread::spawn(move || listener.accept().unwrap().0);
        let stream = TcpStream::connect(addr).unwrap();
        let _peer = held.join().unwrap(); // never read
        let w = StreamWriter::start(stream).unwrap();
        let t0 = Instant::now();
        let mut slowest = Duration::ZERO;
        for _ in 0..4_000 {
            let t = Instant::now();
            assert!(w.send(vec![0u8; 1024]));
            slowest = slowest.max(t.elapsed());
        }
        let took = t0.elapsed();
        assert!(
            w.congested(),
            "4 MB to a peer that never reads is congestion"
        );
        assert!(
            slowest < Duration::from_millis(5) && took < Duration::from_millis(500),
            "send blocked: slowest {slowest:?}, total {took:?}"
        );
        // Mid-write to a peer that never reads: shutting the socket down unblocks the write and
        // the thread ends.
        assert!(!w.finished(), "the writer is blocked in a write");
        w.shutdown();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !w.finished() {
            assert!(
                Instant::now() < deadline,
                "cc-turn-tx still running 2 s after shutdown"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!w.send(vec![0u8; 1]));

        // An idle writer (nothing queued) ends on shutdown too.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let held = std::thread::spawn(move || listener.accept().unwrap().0);
        let idle = StreamWriter::start(TcpStream::connect(addr).unwrap()).unwrap();
        let _peer = held.join().unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert!(!idle.finished());
        idle.shutdown();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !idle.finished() {
            assert!(
                Instant::now() < deadline,
                "idle cc-turn-tx still running after shutdown"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn close_gate_reports_only_after_join() {
        // Closed while joining: never reported, and the join cannot go live.
        let g = CloseGate::new();
        assert!(!g.report());
        assert!(g.closed_while_joining());
        assert!(!g.go_live());
        // Live: reported once.
        let g = CloseGate::new();
        assert!(g.go_live());
        assert!(g.report());
        assert!(!g.report());
        // Our own close: never reported.
        let g = CloseGate::new();
        assert!(g.go_live());
        g.shut();
        assert!(!g.report());
    }
}
