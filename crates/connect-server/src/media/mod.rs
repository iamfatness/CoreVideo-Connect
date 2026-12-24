//! The media side: one thread per show owns every str0m `Rtc`, Opus decoder and encoder of that
//! show's sessions and its [`Mixer`], and ticks every 10 ms on absolute deadlines.
//!
//! Inputs reach the thread on two crossbeam channels: [`Cmd`] from the WebSocket tasks and
//! [`rtc::Packet`] from the UDP reader. Everything it says to a client (`Welcome`, `Talking`,
//! `Config`, call updates, errors) goes into that session's bounded tokio mpsc, so a client sees its
//! messages in the order the mixer made them. A session whose queue is full is dropped rather than
//! letting the media thread wait.
//!
//! Per tick: every session's jitter buffer is stepped; transmitting sessions are decoded (FEC or PLC
//! as the buffer says), the rest skip the decoder; the mixer builds every personal mix; the stereo
//! encodes run in parallel on a rayon pool; frames go to each `Rtc`. Then liveness (3 s without audio
//! while keyed, a dead `Rtc`, media never connected) and `Talking` (at most every 100 ms, only on
//! change).

pub mod clock;
pub mod codec;
pub mod jitter;
pub mod rtc;

use std::collections::{HashMap, HashSet};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::Result;
use connect_mixer::{FRAME, MixError, Mixer, Origin, Stream};
use connect_proto::{
    CallId, CallState, ChannelId, ErrorCode, KeyAction, MemberId, ServerMsg, SessionId, ShowConfig,
    ShowId,
};
use crossbeam_channel::{Receiver, Sender, select};
use rayon::prelude::*;
use str0m::media::{Frequency, MediaKind, MediaTime, Mid, Pt};
use str0m::net::{Protocol, Receive};
use str0m::{Event, IceConnectionState, Input, Output, Rtc};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use jitter::JitterBuffer;
use rtc::{Demux, PACKET_QUEUE, Packet};

/// Tick period.
pub const TICK: Duration = Duration::from_millis(10);
/// A transmitting session with no audio for this long is removed (Review Focus 1).
pub const SILENT_LIMIT: Duration = Duration::from_secs(3);
/// A session whose media never connects is removed after this.
pub const CONNECT_LIMIT: Duration = Duration::from_secs(20);
/// The `Error` message (code `Internal`) sent when media never connected within
/// [`CONNECT_LIMIT`]. The web client matches this exact text (`MEDIA_DID_NOT_CONNECT` in
/// `web/src/net/session.ts`) to tell "UDP blocked" apart from other failures; phase 0 has no
/// dedicated `ErrorCode` for it. `tests::media_did_not_connect_text_is_pinned` keeps both in step.
pub const MEDIA_DID_NOT_CONNECT: &str = "media did not connect";
/// `Talking` is sent at most this often.
pub const TALKING_EVERY: Duration = Duration::from_millis(100);
/// Messages queued per client before it counts as stuck and is dropped.
pub const OUT_QUEUE: usize = 256;
/// Wake this long before a tick, then sleep precisely to it. The last part of the precise sleep
/// is spun ([`clock::Sleeper`]: only the margin the OS has recently been late by; spike: lateness
/// reflects scheduling, not timer slop).
const GUARD: Duration = Duration::from_millis(2);
/// Behind by more than this (a stalled host), the schedule restarts instead of bursting ticks.
const RESYNC: Duration = Duration::from_millis(50);
/// Parallel encode below this many sessions costs more than it saves.
const PAR_MIN: usize = 4;
/// Commands handled per wake, so a flood cannot starve the tick.
const CMD_BATCH: usize = 256;

/// Node-wide counters (reports, tests).
#[derive(Default, Debug)]
pub struct Stats {
    /// Ticks run, all shows.
    pub ticks: AtomicU64,
    /// Ticks that finished after the next deadline.
    pub overruns: AtomicU64,
    /// RTP packets with an empty payload (padding only), dropped before the jitter buffer.
    pub padding_dropped: AtomicU64,
    /// RTP audio packets handed to a jitter buffer.
    pub audio_packets: AtomicU64,
    /// Frames decoded (packet, FEC or PLC).
    pub decoded: AtomicU64,
    /// Largest jitter-buffer extra delay seen, frames.
    pub max_jitter_extra: AtomicU64,
    /// Datagrams the shared socket could not take (send buffer full).
    pub send_dropped: AtomicU64,
    /// Opus encodes run (one per distinct mix per tick).
    pub encodes: AtomicU64,
    /// Time spent in each tick phase, all shows, nanoseconds: see [`Phase`].
    pub phase_ns: [AtomicU64; Phase::COUNT],
}

/// The parts of a tick [`Stats::phase_ns`] times.
#[derive(Clone, Copy, Debug)]
pub enum Phase {
    /// Jitter buffers and decode.
    Decode,
    /// Every personal mix.
    Mix,
    /// Opus encodes.
    Encode,
    /// RTP write, SRTP and the socket.
    Send,
    /// Liveness and `Talking`.
    Rest,
    /// Packets and commands handled between ticks (str0m input, STUN, DTLS, RTCP).
    Input,
}

impl Phase {
    pub const COUNT: usize = 6;
    pub const ALL: [Phase; Phase::COUNT] = [
        Phase::Decode,
        Phase::Mix,
        Phase::Encode,
        Phase::Send,
        Phase::Rest,
        Phase::Input,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Phase::Decode => "decode",
            Phase::Mix => "mix",
            Phase::Encode => "encode",
            Phase::Send => "send",
            Phase::Rest => "rest",
            Phase::Input => "input",
        }
    }
}

impl Stats {
    fn add_phase(&self, p: Phase, since: Instant) -> Instant {
        let now = Instant::now();
        self.phase_ns[p as usize].fetch_add((now - since).as_nanos() as u64, Ordering::Relaxed);
        now
    }
}

/// What the media thread puts in a client's queue.
#[derive(Debug)]
pub enum Outbound {
    Msg(ServerMsg),
    /// Send this, then close the socket.
    Close(ServerMsg),
}

pub type OutTx = mpsc::Sender<Outbound>;

/// Control commands for a show's media thread.
pub enum Cmd {
    Add {
        session: SessionId,
        member: MemberId,
        rtc: Box<Rtc>,
        ufrag: String,
        sdp_answer: String,
        out: OutTx,
        /// Cancelled when this thread lets the session go, for any reason (even a full queue that
        /// could not take a goodbye): the WebSocket task then closes.
        gone: CancellationToken,
        /// `Ok` once `Welcome` is queued.
        reply: oneshot::Sender<Result<(), ErrorCode>>,
    },
    Remove {
        session: SessionId,
    },
    Key {
        session: SessionId,
        channel: ChannelId,
        action: KeyAction,
    },
    /// `level_db` is already checked finite and in range at the wire.
    Listen {
        session: SessionId,
        channel: ChannelId,
        on: bool,
        level_db: f32,
    },
    CallStart {
        session: SessionId,
        to: SessionId,
    },
    CallAnswer {
        session: SessionId,
        call: CallId,
    },
    CallEnd {
        session: SessionId,
        call: CallId,
    },
    CallKey {
        session: SessionId,
        call: CallId,
        down: bool,
    },
    /// A newer, validated show config.
    ApplyConfig(Box<ShowConfig>),
    Stop,
}

/// Test-only fault injection. Costs one relaxed atomic load per tick when unused.
#[doc(hidden)]
pub mod test_hooks {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    static ARMED: AtomicBool = AtomicBool::new(false);
    static SHOWS: Mutex<Vec<String>> = Mutex::new(Vec::new());

    /// Makes the media thread of `show` panic at its next tick.
    pub fn panic_media_thread(show: &str) {
        SHOWS.lock().unwrap().push(show.to_owned());
        ARMED.store(true, Ordering::SeqCst);
    }

    pub(crate) fn take_panic(show: &str) -> bool {
        if !ARMED.load(Ordering::Relaxed) {
            return false;
        }
        let mut shows = SHOWS.lock().unwrap();
        let Some(i) = shows.iter().position(|s| s == show) else {
            return false;
        };
        shows.swap_remove(i);
        if shows.is_empty() {
            ARMED.store(false, Ordering::SeqCst);
        }
        true
    }
}

/// The pool every show's parallel encodes run on: one worker per core
/// ([`clock::encode_threads`]), scheduled below the media threads ([`clock::Role::Encode`]).
fn encode_pool() -> &'static rayon::ThreadPool {
    static POOL: OnceLock<rayon::ThreadPool> = OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(clock::encode_threads())
            .thread_name(|i| format!("opus-enc-{i}"))
            .start_handler(|_| clock::set_thread_role(clock::Role::Encode))
            .build()
            .expect("encode pool")
    })
}

/// A running show's media thread.
pub struct MediaHandle {
    pub cmd: Sender<Cmd>,
    pub packets: Sender<Packet>,
    pub thread: std::thread::JoinHandle<()>,
    /// False once the thread has ended (stopped or panicked).
    pub alive: Arc<AtomicBool>,
}

/// Shared node plumbing every media thread uses.
#[derive(Clone)]
pub struct MediaEnv {
    pub socket: Arc<UdpSocket>,
    pub demux: Arc<Demux>,
    /// The host candidate (public IP and the socket's port): the `destination` of every receive.
    pub local: SocketAddr,
    pub stats: Arc<Stats>,
}

/// Starts the media thread for `show` with its first config.
pub fn spawn(show: &ShowId, cfg: &ShowConfig, env: MediaEnv) -> Result<MediaHandle> {
    let (cmd, cmd_rx) = crossbeam_channel::unbounded();
    let (packets, pkt_rx) = crossbeam_channel::bounded(PACKET_QUEUE);
    let alive = Arc::new(AtomicBool::new(true));
    let thread = Show {
        alive: alive.clone(),
        show: show.clone(),
        mixer: Mixer::new(cfg),
        sessions: Vec::new(),
        index: HashMap::new(),
        inputs: HashMap::new(),
        feeds: HashMap::new(),
        out: HashMap::new(),
        cmd_rx,
        pkt_rx,
        pkt_tx: packets.clone(),
        env,
        talking_dirty: false,
        talking_sent: None,
        dropped: Vec::new(),
        shared: HashMap::new(),
        spare: Vec::new(),
    };
    let thread = std::thread::Builder::new()
        .name(format!("media-{show}"))
        .spawn(move || thread.run())?;
    Ok(MediaHandle {
        cmd,
        packets,
        thread,
        alive,
    })
}

struct Session {
    id: SessionId,
    rtc: Rtc,
    mid: Option<Mid>,
    pt: Option<Pt>,
    connected: bool,
    connected_at: Option<Instant>,
    failed: bool,
    joined: Instant,
    next_timeout: Instant,
    jitter: JitterBuffer,
    dec: opus::Decoder,
    /// Its own encoder, for ticks it mixes alone ([`Stream::Own`]).
    enc: codec::Encoder,
    packet: [u8; codec::MAX_PACKET],
    packet_len: usize,
    /// The mix its downlink carried at the last tick.
    stream: Stream,
    rtp_time: u64,
    last_audio: Option<Instant>,
    transmit_since: Option<Instant>,
    out: OutTx,
    gone: CancellationToken,
    /// Channels in this member's view; `Talking` is filtered to them.
    channels: Vec<ChannelId>,
    talking: Vec<(ChannelId, Vec<SessionId>)>,
}

struct Show {
    show: ShowId,
    alive: Arc<AtomicBool>,
    mixer: Mixer,
    sessions: Vec<Session>,
    index: HashMap<SessionId, usize>,
    /// Every session has an entry from `Add` on, so ticks never allocate for a newcomer.
    inputs: HashMap<SessionId, [f32; FRAME]>,
    /// Decoded feed-track frames. Nothing fills it until the node carries the feed track (phase 1
    /// Task 3), so no feed is heard yet.
    feeds: HashMap<SessionId, [f32; FRAME]>,
    out: HashMap<SessionId, [f32; 2 * FRAME]>,
    cmd_rx: Receiver<Cmd>,
    pkt_rx: Receiver<Packet>,
    pkt_tx: Sender<Packet>,
    env: MediaEnv,
    talking_dirty: bool,
    talking_sent: Option<Instant>,
    /// Sessions whose queue overflowed or that must go; removed after the current step.
    dropped: Vec<(SessionId, Option<ServerMsg>)>,
    /// One encoder per shared mix (spec section 6), by the mixer's id.
    shared: HashMap<u64, SharedEnc>,
    /// Encoders of retired shared mixes, reused for new ones.
    spare: Vec<codec::Encoder>,
}

/// Retired encoders kept for reuse.
const SPARE_ENCODERS: usize = 8;

/// The encoder of one shared mix and this tick's packet, sent to every session on it.
struct SharedEnc {
    enc: codec::Encoder,
    packet: [u8; codec::MAX_PACKET],
    len: usize,
    /// A session is on it this tick.
    used: bool,
    /// A connected session is on it this tick (otherwise nothing is encoded).
    connected: bool,
}

/// What `Cmd::Add` carries, unpacked.
struct NewSession {
    session: SessionId,
    member: MemberId,
    rtc: Rtc,
    ufrag: String,
    sdp_answer: String,
    out: OutTx,
    gone: CancellationToken,
}

enum Flow {
    Go,
    Stop,
}

fn not_permitted(what: &str) -> ServerMsg {
    ServerMsg::Error {
        code: ErrorCode::NotPermitted,
        message: what.into(),
    }
}

impl Show {
    fn run(mut self) {
        clock::set_thread_role(clock::Role::Media);
        let mut sleeper = clock::Sleeper::default();
        tracing::info!(show = %self.show, "media thread up");
        let mut next_tick = Instant::now() + TICK;
        'ticks: loop {
            // Wait for input until just before the tick.
            loop {
                let now = Instant::now();
                if now + GUARD >= next_tick {
                    break;
                }
                let due = self.earliest_timeout();
                if due <= now {
                    self.timeouts(now);
                    continue;
                }
                let wait = due.min(next_tick - GUARD) - now;
                let flow = select! {
                    recv(self.cmd_rx) -> c => match c {
                        Ok(c) => {
                            let t = Instant::now();
                            let f = self.command(c);
                            self.env.stats.add_phase(Phase::Input, t);
                            f
                        }
                        Err(_) => Flow::Stop,
                    },
                    recv(self.pkt_rx) -> p => {
                        if let Ok(p) = p {
                            let t = Instant::now();
                            self.packet(p);
                            self.env.stats.add_phase(Phase::Input, t);
                        }
                        Flow::Go
                    },
                    default(wait) => Flow::Go,
                };
                self.reap();
                if let Flow::Stop = flow {
                    break 'ticks;
                }
            }
            sleeper.sleep_until(next_tick);
            let input = Instant::now();
            // Everything that arrived before the deadline makes this tick.
            for _ in 0..CMD_BATCH {
                match self.cmd_rx.try_recv() {
                    Ok(c) => {
                        if let Flow::Stop = self.command(c) {
                            break 'ticks;
                        }
                    }
                    Err(_) => break,
                }
            }
            while let Ok(p) = self.pkt_rx.try_recv() {
                self.packet(p);
            }
            let start = self.env.stats.add_phase(Phase::Input, input);
            self.tick(start);
            self.reap();
            let end = Instant::now();
            self.env.stats.ticks.fetch_add(1, Ordering::Relaxed);
            next_tick += TICK;
            if end > next_tick {
                self.env.stats.overruns.fetch_add(1, Ordering::Relaxed);
                if end > next_tick + RESYNC {
                    tracing::warn!(
                        show = %self.show,
                        behind_ms = (end - next_tick).as_millis() as u64,
                        "media thread fell behind; restarting the tick schedule"
                    );
                    next_tick = end + TICK;
                }
            }
        }
        tracing::info!(show = %self.show, "media thread down");
    }

    fn earliest_timeout(&self) -> Instant {
        self.sessions
            .iter()
            .map(|s| s.next_timeout)
            .min()
            .unwrap_or_else(|| Instant::now() + Duration::from_secs(1))
    }

    fn timeouts(&mut self, now: Instant) {
        for i in 0..self.sessions.len() {
            if self.sessions[i].next_timeout <= now {
                if let Err(e) = self.sessions[i].rtc.handle_input(Input::Timeout(now)) {
                    tracing::warn!(session = self.sessions[i].id, "rtc timeout: {e}");
                    self.sessions[i].failed = true;
                }
                self.drain(i, now);
            }
        }
    }

    fn packet(&mut self, p: Packet) {
        let Some(&i) = self.index.get(&p.session) else {
            return;
        };
        let Ok(contents) = p.data.as_slice().try_into() else {
            return;
        };
        let input = Input::Receive(
            p.at,
            Receive {
                proto: Protocol::Udp,
                source: p.source,
                destination: self.env.local,
                contents,
            },
        );
        let s = &mut self.sessions[i];
        // For STUN, accepts() checks the ufrag and MESSAGE-INTEGRITY against this session's
        // credentials: only then may the source address carry this session's DTLS and RTP.
        if !s.rtc.accepts(&input) {
            return;
        }
        if let Some(seen) = &p.seen {
            self.env.demux.mark_seen(seen, p.at);
        }
        if let Err(e) = s.rtc.handle_input(input) {
            tracing::debug!(session = s.id, "rtc input: {e}");
        }
        if rtc::is_stun(&p.data) {
            self.env
                .demux
                .bind(p.source, p.session, self.pkt_tx.clone(), p.at);
        }
        self.drain(i, p.at);
    }

    /// Runs `Rtc::poll_output` until it asks for a timeout.
    fn drain(&mut self, i: usize, now: Instant) {
        let stats = &self.env.stats;
        let s = &mut self.sessions[i];
        loop {
            match s.rtc.poll_output() {
                Ok(Output::Timeout(t)) => {
                    s.next_timeout = t;
                    return;
                }
                Ok(Output::Transmit(t)) => {
                    if self.env.socket.send_to(&t.contents, t.destination).is_err() {
                        stats.send_dropped.fetch_add(1, Ordering::Relaxed);
                    }
                }
                Ok(Output::Event(e)) => match e {
                    Event::Connected => {
                        s.connected = true;
                        s.connected_at = Some(now);
                        self.env.demux.set_connected(s.id, true);
                        tracing::info!(session = s.id, "media connected");
                    }
                    Event::MediaAdded(m) if m.kind == MediaKind::Audio => {
                        s.mid = Some(m.mid);
                    }
                    Event::MediaData(d) => {
                        if d.data.is_empty() {
                            // RTP padding (Chrome probes about every 5 s): not audio, never decoded.
                            stats.padding_dropped.fetch_add(1, Ordering::Relaxed);
                            continue;
                        }
                        stats.audio_packets.fetch_add(1, Ordering::Relaxed);
                        s.last_audio = Some(now);
                        s.jitter.push(**d.seq_range.start() as u16, d.data);
                    }
                    Event::IceConnectionStateChange(st) => {
                        tracing::debug!(session = s.id, "ice {st:?}");
                        if st == IceConnectionState::Disconnected {
                            self.env.demux.set_connected(s.id, false);
                        }
                    }
                    _ => {}
                },
                Err(e) => {
                    tracing::warn!(session = s.id, "rtc: {e}");
                    s.failed = true;
                    s.next_timeout = now + Duration::from_secs(1);
                    return;
                }
            }
        }
    }

    /// Queues `m` for `session`; a full queue drops the session.
    fn send(&mut self, session: SessionId, m: ServerMsg) {
        let Some(&i) = self.index.get(&session) else {
            return;
        };
        if let Err(e) = self.sessions[i].out.try_send(Outbound::Msg(m)) {
            if let mpsc::error::TrySendError::Full(_) = e {
                tracing::warn!(session, "client queue full; dropping the session");
            }
            self.dropped.push((session, None));
        }
    }

    /// Every call as (call, lower session, higher session).
    fn calls(&self) -> Vec<(CallId, SessionId, SessionId)> {
        let mut v = Vec::new();
        for s in &self.sessions {
            for (call, peer, _) in self.mixer.calls_of(s.id) {
                if s.id < peer {
                    v.push((call, s.id, peer));
                }
            }
        }
        v
    }

    /// Tells both sides of every call in `before` that is gone now.
    fn calls_ended(&mut self, before: Vec<(CallId, SessionId, SessionId)>, reason: &str) {
        let now: HashSet<CallId> = self.calls().into_iter().map(|c| c.0).collect();
        for (call, a, b) in before {
            if !now.contains(&call) {
                for s in [a, b] {
                    self.send(
                        s,
                        ServerMsg::CallUpdate {
                            call,
                            state: CallState::Ended {
                                reason: reason.into(),
                            },
                        },
                    );
                }
            }
        }
    }

    /// Takes a session out of the mixer and this thread (keys released, calls ended and both sides
    /// told). `last` is queued before the close; `None` closes silently.
    fn remove(&mut self, session: SessionId, last: Option<ServerMsg>, reason: &str) {
        if !self.index.contains_key(&session) {
            return;
        }
        let before = self.calls();
        self.mixer.remove_session(session);
        self.calls_ended(before, reason);
        self.forget(session, last);
    }

    /// Drops a session's media state (already out of the mixer).
    fn forget(&mut self, session: SessionId, last: Option<ServerMsg>) {
        let Some(i) = self.index.remove(&session) else {
            return;
        };
        let mut s = self.sessions.swap_remove(i);
        if let Some(moved) = self.sessions.get(i) {
            self.index.insert(moved.id, i);
        }
        self.env.demux.remove(session);
        self.inputs.remove(&session);
        self.out.remove(&session);
        s.rtc.disconnect();
        if let Some(m) = last {
            let _ = s.out.try_send(Outbound::Close(m));
        }
        // Always: a full queue may have refused the goodbye, and the WebSocket task must not keep a
        // session the mixer no longer has.
        s.gone.cancel();
        self.talking_dirty = true;
    }

    /// Removes what `send` or the liveness checks marked.
    fn reap(&mut self) {
        while let Some((s, last)) = self.dropped.pop() {
            self.remove(s, last, "left");
        }
    }

    fn command(&mut self, c: Cmd) -> Flow {
        match c {
            Cmd::Add {
                session,
                member,
                rtc,
                ufrag,
                sdp_answer,
                out,
                gone,
                reply,
            } => {
                let r = self.add(NewSession {
                    session,
                    member,
                    rtc: *rtc,
                    ufrag,
                    sdp_answer,
                    out,
                    gone: gone.clone(),
                });
                if r.is_err() {
                    gone.cancel();
                }
                let ok = r.is_ok();
                if reply.send(r).is_err() && ok {
                    // The WebSocket task is gone already.
                    self.remove(session, None, "left");
                }
            }
            Cmd::Remove { session } => self.remove(session, None, "left"),
            Cmd::Key {
                session,
                channel,
                action,
            } => {
                if self.mixer.key(session, channel, action).is_err() {
                    self.send(session, not_permitted("no talk permission on that channel"));
                }
                self.talking_dirty = true;
            }
            Cmd::Listen {
                session,
                channel,
                on,
                level_db,
            } => {
                if self.mixer.listen(session, channel, on, level_db).is_err() {
                    self.send(
                        session,
                        not_permitted("no listen permission on that channel"),
                    );
                }
            }
            Cmd::CallStart { session, to } => match self.mixer.call_start(session, to) {
                Ok(call) => {
                    self.send(
                        session,
                        ServerMsg::CallUpdate {
                            call,
                            state: CallState::Ringing,
                        },
                    );
                    self.send(
                        to,
                        ServerMsg::CallIncoming {
                            call,
                            from: session,
                        },
                    );
                }
                Err(_) => self.send(session, not_permitted("call refused")),
            },
            Cmd::CallAnswer { session, call } => match self.mixer.call_answer(session, call) {
                Ok(()) => {
                    let peer = self.peer(session, call);
                    for s in [Some(session), peer].into_iter().flatten() {
                        self.send(
                            s,
                            ServerMsg::CallUpdate {
                                call,
                                state: CallState::Active,
                            },
                        );
                    }
                }
                Err(e) => self.send(session, call_error(e)),
            },
            Cmd::CallEnd { session, call } => {
                let before = self.calls();
                match self.mixer.call_end(session, call) {
                    Ok(()) => self.calls_ended(before, "ended"),
                    Err(e) => self.send(session, call_error(e)),
                }
            }
            Cmd::CallKey {
                session,
                call,
                down,
            } => {
                if let Err(e) = self.mixer.call_key(session, call, down) {
                    self.send(session, call_error(e));
                }
            }
            Cmd::ApplyConfig(cfg) => self.apply_config(&cfg),
            Cmd::Stop => return Flow::Stop,
        }
        Flow::Go
    }

    fn peer(&self, session: SessionId, call: CallId) -> Option<SessionId> {
        self.mixer
            .calls_of(session)
            .into_iter()
            .find(|c| c.0 == call)
            .map(|c| c.1)
    }

    fn add(&mut self, n: NewSession) -> Result<(), ErrorCode> {
        let NewSession {
            session,
            member,
            rtc,
            ufrag,
            sdp_answer,
            out,
            gone,
        } = n;
        if self.index.contains_key(&session) {
            return Err(ErrorCode::Internal);
        }
        let view = match self.mixer.add_session(session, &member) {
            Ok(v) => v,
            Err(MixError::UnknownMember) => return Err(ErrorCode::NotAMember),
            Err(_) => return Err(ErrorCode::Internal),
        };
        let (dec, enc) = match (codec::decoder(), codec::encoder()) {
            (Ok(d), Ok(e)) => (d, e),
            _ => {
                self.mixer.remove_session(session);
                return Err(ErrorCode::Internal);
            }
        };
        let channels = view.channels.iter().map(|c| c.channel.id).collect();
        let welcome = ServerMsg::Welcome {
            session,
            member,
            sdp_answer,
            show: view,
        };
        if out.try_send(Outbound::Msg(welcome)).is_err() {
            self.mixer.remove_session(session);
            return Err(ErrorCode::Internal);
        }
        let now = Instant::now();
        self.index.insert(session, self.sessions.len());
        self.sessions.push(Session {
            id: session,
            rtc,
            mid: None,
            pt: None,
            connected: false,
            connected_at: None,
            failed: false,
            joined: now,
            next_timeout: now,
            jitter: JitterBuffer::new(),
            dec,
            enc,
            packet: [0; codec::MAX_PACKET],
            packet_len: 0,
            stream: Stream::Own,
            rtp_time: 0,
            last_audio: None,
            transmit_since: None,
            out,
            gone,
            channels,
            talking: Vec::new(),
        });
        // Carried review item: the tick never allocates for a newcomer.
        self.inputs.insert(session, [0.0; FRAME]);
        self.out.insert(session, [0.0; 2 * FRAME]);
        self.env.demux.add(ufrag, session, self.pkt_tx.clone());
        self.talking_dirty = true;
        let i = self.sessions.len() - 1;
        self.drain(i, now);
        Ok(())
    }

    fn apply_config(&mut self, cfg: &ShowConfig) {
        let before = self.calls();
        let removed = self.mixer.apply_config(cfg);
        // Calls of removed members ended inside apply_config: tell both sides (the removed side
        // still has its queue here).
        self.calls_ended(before, "removed from the show");
        for s in removed {
            self.forget(
                s,
                Some(ServerMsg::Error {
                    code: ErrorCode::NotAMember,
                    message: "removed from the show".into(),
                }),
            );
        }
        let ids: Vec<SessionId> = self.sessions.iter().map(|s| s.id).collect();
        for id in ids {
            if let Some(view) = self.mixer.view(id) {
                let i = self.index[&id];
                self.sessions[i].channels = view.channels.iter().map(|c| c.channel.id).collect();
                self.send(id, ServerMsg::Config { show: view });
            }
        }
        self.talking_dirty = true;
        tracing::info!(show = %self.show, version = cfg.version, "config applied");
    }

    /// Moves every session to the stream the mixer gave it this tick, keeping each listener's
    /// Opus stream continuous: a new shared mix's encoder starts as a copy of the encoder of the
    /// stream it continues ([`Mixer::shared_origin`]), and a session leaving a shared mix continues
    /// from that mix's encoder. The mixer moves a session onto a shared mix already in use only
    /// after both were silent for `connect_mixer::QUIET_TICKS` ticks, so no switch is heard.
    fn follow_streams(&mut self) {
        for g in self.shared.values_mut() {
            g.used = false;
            g.connected = false;
        }
        // New shared mixes first, while every previous encoder is still there to copy.
        for (id, _, _) in self.mixer.shared() {
            if self.shared.contains_key(&id) {
                continue;
            }
            let enc = match self.spare.pop() {
                Some(mut e) => e.reset().map(|()| e),
                None => codec::encoder(),
            };
            let mut enc = match enc {
                Ok(e) => e,
                Err(e) => {
                    // Its sessions mix alone below (the mixer wrote their `out` too).
                    tracing::warn!(show = %self.show, "shared encoder: {e}");
                    continue;
                }
            };
            match self.mixer.shared_origin(id) {
                Some(Origin::Own(sid)) => {
                    if let Some(&i) = self.index.get(&sid) {
                        enc.copy_from(&self.sessions[i].enc);
                    }
                }
                Some(Origin::Shared(prev)) => {
                    if let Some(p) = self.shared.get(&prev) {
                        enc.copy_from(&p.enc);
                    }
                }
                Some(Origin::New) | None => {}
            }
            self.shared.insert(
                id,
                SharedEnc {
                    enc,
                    packet: [0; codec::MAX_PACKET],
                    len: 0,
                    used: false,
                    connected: false,
                },
            );
        }
        for s in &mut self.sessions {
            let mut next = self.mixer.stream(s.id).unwrap_or(Stream::Own);
            if let Stream::Shared(id) = next
                && !self.shared.contains_key(&id)
            {
                next = Stream::Own;
            }
            match next {
                Stream::Shared(id) => {
                    if let Some(g) = self.shared.get_mut(&id) {
                        g.used = true;
                        g.connected |= s.connected;
                    }
                }
                Stream::Own => {
                    if let Stream::Shared(prev) = s.stream
                        && let Some(p) = self.shared.get(&prev)
                    {
                        s.enc.copy_from(&p.enc);
                    }
                }
            }
            s.stream = next;
        }
        if self.shared.values().any(|g| !g.used) {
            let retired: Vec<u64> = self
                .shared
                .iter()
                .filter(|(_, g)| !g.used)
                .map(|(id, _)| *id)
                .collect();
            for id in retired {
                if let Some(g) = self.shared.remove(&id)
                    && self.spare.len() < SPARE_ENCODERS
                {
                    self.spare.push(g.enc);
                }
            }
        }
    }

    fn tick(&mut self, now: Instant) {
        if test_hooks::take_panic(&self.show) {
            panic!("test hook: media thread panic for show {}", self.show);
        }
        let stats = self.env.stats.clone();
        let mut t = Instant::now();
        // 1. Jitter buffers and decode.
        for s in &mut self.sessions {
            let play = s.jitter.tick();
            stats
                .max_jitter_extra
                .fetch_max(s.jitter.extra() as u64, Ordering::Relaxed);
            let transmitting = self.mixer.is_transmitting(s.id);
            match (transmitting, s.transmit_since) {
                (true, None) => s.transmit_since = Some(now),
                (false, Some(_)) => s.transmit_since = None,
                _ => {}
            }
            let Some(pcm) = self.inputs.get_mut(&s.id) else {
                continue;
            };
            if transmitting {
                if codec::decode(&mut s.dec, &play, pcm) != codec::Decoded::Silence {
                    stats.decoded.fetch_add(1, Ordering::Relaxed);
                }
            } else {
                // Not keyed: the mixer ignores this input; skip the decoder, keep the buffer flowing.
                pcm.fill(0.0);
            }
        }

        t = stats.add_phase(Phase::Decode, t);
        // 2. Every personal mix.
        self.mixer.mix(&self.inputs, &self.feeds, &mut self.out);
        t = stats.add_phase(Phase::Mix, t);

        // 3. Encode: once per shared mix and once per session that mixes alone; in parallel when
        // it pays.
        self.follow_streams();
        let out = &self.out;
        let mixer = &self.mixer;
        let own = |s: &mut Session| {
            s.packet_len = match (s.connected, s.stream, out.get(&s.id)) {
                (true, Stream::Own, Some(pcm)) => codec::encode(&mut s.enc, pcm, &mut s.packet),
                _ => 0,
            };
        };
        let shared = |(id, g): (&u64, &mut SharedEnc)| {
            g.len = match (g.connected, mixer.shared_mix(*id)) {
                (true, Some(pcm)) => codec::encode(&mut g.enc, pcm, &mut g.packet),
                _ => 0,
            };
        };
        let jobs = self.shared.len()
            + self
                .sessions
                .iter()
                .filter(|s| s.stream == Stream::Own)
                .count();
        if jobs >= PAR_MIN {
            let (sessions, groups) = (&mut self.sessions, &mut self.shared);
            encode_pool().install(|| {
                rayon::join(
                    || sessions.par_iter_mut().for_each(own),
                    || groups.par_iter_mut().for_each(shared),
                )
            });
        } else {
            self.sessions.iter_mut().for_each(own);
            self.shared.iter_mut().for_each(shared);
        }
        stats.encodes.fetch_add(
            (self.sessions.iter().filter(|s| s.packet_len > 0).count()
                + self.shared.values().filter(|g| g.len > 0).count()) as u64,
            Ordering::Relaxed,
        );
        t = stats.add_phase(Phase::Encode, t);

        // 4. Send.
        for i in 0..self.sessions.len() {
            let s = &mut self.sessions[i];
            let payload: &[u8] = match s.stream {
                Stream::Own => &s.packet[..s.packet_len],
                Stream::Shared(id) => match self.shared.get(&id) {
                    Some(g) if s.connected => &g.packet[..g.len],
                    _ => &[],
                },
            };
            if payload.is_empty() {
                continue;
            }
            let Some(mid) = s.mid else { continue };
            if s.pt.is_none() {
                s.pt = s.rtc.writer(mid).and_then(|w| {
                    w.payload_params()
                        .find(|p| p.spec().codec == str0m::format::Codec::Opus)
                        .map(|p| p.pt())
                });
            }
            let (Some(pt), Some(w)) = (s.pt, s.rtc.writer(mid)) else {
                continue;
            };
            let t = MediaTime::new(s.rtp_time, Frequency::FORTY_EIGHT_KHZ);
            if let Err(e) = w.write(pt, now, t, payload) {
                tracing::debug!(session = s.id, "write: {e}");
            }
            s.rtp_time += FRAME as u64;
            self.drain(i, now);
        }

        t = stats.add_phase(Phase::Send, t);
        // 5. Liveness.
        for s in &self.sessions {
            let reason = if s.failed || !s.rtc.is_alive() {
                Some("media connection closed")
            } else if !s.connected && now.duration_since(s.joined) > CONNECT_LIMIT {
                Some(MEDIA_DID_NOT_CONNECT)
            } else if let (Some(since), Some(up)) = (s.transmit_since, s.connected_at) {
                // From the latest of: keyed, media connected, last audio. Keying before ICE has
                // connected is not a dropped connection (CONNECT_LIMIT covers that case).
                let heard = s.last_audio.map_or(since, |a| a.max(since)).max(up);
                (now.duration_since(heard) > SILENT_LIMIT).then_some("no audio for 3 s while keyed")
            } else {
                None
            };
            if let Some(reason) = reason {
                tracing::info!(session = s.id, reason, "removing session");
                self.dropped.push((
                    s.id,
                    Some(ServerMsg::Error {
                        code: ErrorCode::Internal,
                        message: reason.into(),
                    }),
                ));
            }
        }
        if !self.dropped.is_empty() {
            self.reap();
        }

        // 6. Talking.
        if self.talking_dirty
            && self
                .talking_sent
                .is_none_or(|t| now.duration_since(t) >= TALKING_EVERY)
        {
            self.talking_dirty = false;
            self.talking_sent = Some(now);
            let all = self.mixer.talking().channels;
            let mut sends = Vec::new();
            for s in &mut self.sessions {
                let mine: Vec<(ChannelId, Vec<SessionId>)> = all
                    .iter()
                    .filter(|(c, _)| s.channels.contains(c))
                    .cloned()
                    .collect();
                if mine != s.talking {
                    s.talking = mine.clone();
                    sends.push((s.id, mine));
                }
            }
            for (id, channels) in sends {
                self.send(
                    id,
                    ServerMsg::Talking {
                        channels,
                        ifbs: Vec::new(),
                    },
                );
            }
        }
        stats.add_phase(Phase::Rest, t);
    }
}

impl Drop for Show {
    /// Runs on every exit, a panic included: every session is told and closed and its routes
    /// removed, and the runtime sees the thread is gone (the next join starts a new one).
    fn drop(&mut self) {
        self.alive.store(false, Ordering::SeqCst);
        let panicked = std::thread::panicking();
        if panicked {
            tracing::error!(
                show = %self.show,
                sessions = self.sessions.len(),
                "MEDIA THREAD PANICKED; closing every session of the show"
            );
        }
        let message = if panicked {
            "media failed"
        } else {
            "show stopped"
        };
        for s in &self.sessions {
            self.env.demux.remove(s.id);
            let _ = s.out.try_send(Outbound::Close(ServerMsg::Error {
                code: ErrorCode::Internal,
                message: message.into(),
            }));
            s.gone.cancel();
        }
    }
}

fn call_error(e: MixError) -> ServerMsg {
    match e {
        MixError::NoSuchCall => not_permitted("no such call"),
        _ => not_permitted("not permitted on that call"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The web client recognises this failure by its exact text (no `ErrorCode` for it in phase 0):
    /// change both together. See `MEDIA_DID_NOT_CONNECT` in web/src/net/session.ts.
    #[test]
    fn media_did_not_connect_text_is_pinned() {
        assert_eq!(MEDIA_DID_NOT_CONNECT, "media did not connect");
        let web = include_str!("../../../../web/src/net/session.ts");
        assert!(
            web.contains(&format!(
                "export const MEDIA_DID_NOT_CONNECT = \"{MEDIA_DID_NOT_CONNECT}\";"
            )),
            "web/src/net/session.ts must match the node's media-did-not-connect text"
        );
    }

    #[test]
    fn tick_guard_leaves_room_for_the_spin() {
        assert!(GUARD > clock::SPIN_MAX);
    }
}
