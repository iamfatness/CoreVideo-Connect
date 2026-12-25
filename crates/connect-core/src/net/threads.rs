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
//! - `cc-uplink`: unparked by the capture end per 10 ms frame; encodes it while tx is on.
//! - `cc-playout`: unparked by the render end after every callback and by `cc-net` per packet;
//!   feeds the jitter buffer and keeps the render ring filled.

use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::thread::Thread;
use std::time::{Duration, Instant};

use str0m::format::Codec;
use str0m::media::{Frequency, MediaKind, MediaTime, Mid, Pt};
use str0m::net::{Protocol, Receive};
use str0m::{Event, IceConnectionState, Input, Output, Rtc};

use super::peer::Dest;
use crate::audio::{Ear, FRAME, PlayoutSide, UpEncoder, UplinkSide};
use crate::session::{CloseReason, SessionEvent};

/// No downlink RTP for this long after connecting: media lost.
pub(crate) const MEDIA_LOST_AFTER: Duration = Duration::from_secs(3);
/// `cc-net` wakes at least this often (str0m timeouts, the media-lost check, stop).
const NET_TICK: Duration = Duration::from_millis(50);
/// `cc-uplink` and `cc-playout` re-check stop at least this often while nothing wakes them.
const IDLE_PARK: Duration = Duration::from_millis(20);

/// State shared by the session and its threads.
pub(crate) struct NetShared {
    pub stop: AtomicBool,
    pub connected: AtomicBool,
    /// A close was reported (WebSocket or media); shared with the control reader.
    pub closed: Arc<AtomicBool>,
    pub tx: AtomicBool,
    /// Test only: uplink RTP drop probability, parts per million.
    pub loss_ppm: AtomicU64,
    pub sent: AtomicU64,
    pub dropped: AtomicU64,
    /// Test only: drop every downlink frame (as if the downlink stopped).
    pub drop_downlink: AtomicBool,
}

impl NetShared {
    pub fn new(closed: Arc<AtomicBool>) -> Self {
        Self {
            stop: AtomicBool::new(false),
            connected: AtomicBool::new(false),
            closed,
            tx: AtomicBool::new(false),
            loss_ppm: AtomicU64::new(0),
            sent: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            drop_downlink: AtomicBool::new(false),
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
}

pub(crate) fn sock_rx(socket: UdpSocket, shared: Arc<NetShared>, out: Sender<Datagram>) {
    let _ = connect_rt::realtime_thread();
    let _ = socket.set_read_timeout(None);
    let mut buf = vec![0u8; 2048];
    while !shared.stop.load(Ordering::Acquire) {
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
    pub dgrams: Receiver<Datagram>,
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
        dgrams,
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
    let lost = |shared: &NetShared| {
        if !shared.closed.swap(true, Ordering::AcqRel) {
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
                    Event::Connected => {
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
        // 3. Input or timeout.
        let now = Instant::now();
        let wait = timeout.saturating_duration_since(now).min(NET_TICK);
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
                            destination: dest.for_source(d.source),
                            contents,
                        },
                    ));
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                let _ = rtc.handle_input(Input::Timeout(Instant::now()));
            }
            Err(RecvTimeoutError::Disconnected) => break 'run,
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
    let mut enc = UpEncoder::new();
    let mut out = [0u8; 1500];
    // RTP time follows the capture clock: every captured frame advances it, sent or not.
    let mut k: u64 = 0;
    while !shared.stop.load(Ordering::Acquire) {
        while let Some(f) = up.take_frame() {
            k += 1;
            if !shared.tx.load(Ordering::Acquire) || !shared.connected.load(Ordering::Acquire) {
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
                up.register(None);
                return up;
            }
            waker.wake();
        }
        std::thread::park_timeout(IDLE_PARK);
    }
    up.register(None);
    up
}

pub(crate) fn playout(
    mut play: PlayoutSide,
    shared: Arc<NetShared>,
    packets: Receiver<DownPacket>,
    cmds: Receiver<AudioCmd>,
) -> PlayoutSide {
    let _ = connect_rt::realtime_thread();
    play.register(Some(std::thread::current()));
    while !shared.stop.load(Ordering::Acquire) {
        while let Ok(c) = cmds.try_recv() {
            match c {
                AudioCmd::Ear(e) => play.set_ear(e),
                AudioCmd::Ring(on) => play.ring(on),
                AudioCmd::Signal => play.signal(),
                AudioCmd::SidetoneDb(db) => play.set_sidetone_db(db),
            }
        }
        while let Ok(p) = packets.try_recv() {
            play.push_packet(p.seq, p.ts, &p.data);
        }
        play.fill();
        std::thread::park_timeout(IDLE_PARK);
    }
    play.register(None);
    play
}
