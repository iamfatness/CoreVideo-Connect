//! The media side: one thread per show owns every str0m `Rtc`, Opus decoder and encoder of that
//! show's sessions and its [`Mixer`], and ticks every 10 ms on absolute deadlines.
//!
//! Inputs reach the thread on two crossbeam channels: [`Cmd`] from the WebSocket tasks and
//! [`rtc::Packet`] from the UDP reader. Everything it says to a client (`Welcome`, `Talking`,
//! `Config`, call updates, feed state, call signals, mic kills, reply targets, errors) goes into
//! that session's bounded tokio mpsc, so a client sees its messages in the order the mixer made
//! them. A session whose queue is full is dropped rather than letting the media thread wait.
//!
//! Per tick: every session's jitter buffer is stepped; transmitting sessions are decoded (FEC or PLC
//! as the buffer says), the rest skip the decoder; publishing sessions' feed m-lines are decoded
//! ([`feed`]); the mixer builds every personal mix; the stereo encodes run in parallel on a rayon
//! pool; frames go to each `Rtc`. Then liveness (3 s without audio while keyed, a dead `Rtc`, media
//! never connected; a feed with no audio for 3 s stops publishing, the session stays) and the
//! status messages: `Talking`, `FeedState` (each at most every 100 ms, only on change, filtered to
//! what the member may see), `ReplyTarget` (per session, at most every 100 ms, only on change) and
//! `Tally` (every session re-evaluated on each tally feed message and at least every 100 ms by
//! [`crate::tally::tally_state`] for its member's PIN; sent only on change, so a member without a
//! PIN is told `None` once).

pub mod clock;
pub mod codec;
pub mod feed;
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
    CallId, CallState, ChannelId, ErrorCode, FeedId, IfbId, KeyAction, MemberId, Reply, ServerMsg,
    SessionId, ShowConfig, ShowId, ShowView, TallyState,
};
use crossbeam_channel::{Receiver, Sender, select};
use rayon::prelude::*;
use str0m::media::{Frequency, MediaKind, MediaTime, Mid, Pt};
use str0m::net::{Protocol, Receive};
use str0m::{Event, IceConnectionState, Input, Output, Rtc};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use feed::{FeedInput, FeedTrack};
use jitter::JitterBuffer;
use rtc::{Demux, PACKET_QUEUE, Packet};

use crate::tally::{TallyFeed, tally_state};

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
/// `Talking` and `FeedState` (per show) and `ReplyTarget` (per session) are sent at most this often.
pub const TALKING_EVERY: Duration = Duration::from_millis(100);
/// One call signal per member per this long (spec 7); more get `RateLimited`.
pub const CALL_SIGNAL_EVERY: Duration = Duration::from_secs(3);
/// After a mic kill, the killed session's key Downs and Latches (and call keys down) are dropped
/// for this long, so a press already in flight cannot undo the kill at once (R28).
pub const KILL_GUARD: Duration = Duration::from_millis(500);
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
        /// The voice m-line (mic up, mix down).
        voice_mid: Mid,
        /// The feed uplink m-line, when the offer had one.
        feed_mid: Option<Mid>,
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
    /// `level_db` and `pan` are finite or NaN (NaN: the feed assign's value).
    FeedListen {
        session: SessionId,
        feed: FeedId,
        on: bool,
        level_db: f32,
        pan: f32,
    },
    FeedPublish {
        session: SessionId,
        feed: FeedId,
        on: bool,
    },
    IfbKey {
        session: SessionId,
        ifb: IfbId,
        action: KeyAction,
    },
    AllTalk {
        session: SessionId,
        action: KeyAction,
    },
    CallSignal {
        session: SessionId,
        channel: ChannelId,
    },
    MicKill {
        session: SessionId,
        target: SessionId,
    },
    /// A newer, validated show config.
    ApplyConfig(Box<ShowConfig>),
    /// A tally feed message for the show (`None`: no member is bound any more).
    Tally(Option<TallyFeed>),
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

thread_local! { static DIAG_PAR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
/// DIAG: seconds since the Unix epoch, for correlating with the test client.
pub fn diag_t() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
        % 1000.0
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
        feeds_dirty: false,
        feeds_sent: None,
        live: Vec::new(),
        ifb_talents: ifb_talents(cfg),
        pins: tally_pins(cfg),
        tally: None,
        tally_dirty: false,
        tally_eval: None,
        signals: HashMap::new(),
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

/// Every IFB with its talent member.
fn ifb_talents(cfg: &ShowConfig) -> Vec<(IfbId, MemberId)> {
    cfg.ifbs.iter().map(|i| (i.id, i.talent.clone())).collect()
}

/// Every member bound to a tally PIN, with its PIN.
fn tally_pins(cfg: &ShowConfig) -> HashMap<MemberId, u32> {
    cfg.members
        .iter()
        .filter_map(|m| m.tally_pin.map(|p| (m.id.clone(), p)))
        .collect()
}

struct Session {
    id: SessionId,
    member: MemberId,
    rtc: Rtc,
    /// The voice m-line: mic up, mix down.
    mid: Option<Mid>,
    /// The feed uplink m-line, when the offer had one.
    feed: Option<FeedTrack>,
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
    /// IFBs this member is party to (may key, or is the talent of); `Talking.ifbs` is filtered to
    /// them.
    ifbs: Vec<IfbId>,
    talking_ifbs: Vec<(IfbId, Vec<SessionId>)>,
    /// Feeds in this member's view (may listen or publish); `FeedState` is filtered to them.
    feed_ids: Vec<FeedId>,
    /// The `FeedState` it was last sent.
    feed_live: Vec<FeedId>,
    /// The `ReplyTarget` it was last sent, and when.
    reply: Option<Reply>,
    reply_sent: Option<Instant>,
    /// When a mic kill last landed on it ([`KILL_GUARD`]).
    killed_at: Option<Instant>,
    /// The controller session of that last kill (named again when a guarded press is dropped).
    killed_by: SessionId,
    /// The `Tally` state it was last sent (`None`: nothing sent yet).
    tally_sent: Option<Option<TallyState>>,
}

impl Session {
    /// Points the status filters at a new view of the show.
    fn set_view(&mut self, view: &ShowView, talents: &[(IfbId, MemberId)]) {
        self.channels = view.channels.iter().map(|c| c.channel.id).collect();
        self.feed_ids = view.feeds.iter().map(|f| f.id).collect();
        let mut ifbs: Vec<IfbId> = view.ifbs.iter().map(|i| i.id).collect();
        ifbs.extend(
            talents
                .iter()
                .filter(|(_, t)| *t == self.member)
                .map(|(i, _)| *i),
        );
        ifbs.sort_unstable();
        ifbs.dedup();
        self.ifbs = ifbs;
    }

    /// Whether a press from this session lands inside the guard after a mic kill.
    fn kill_guarded(&self, now: Instant) -> bool {
        self.killed_at
            .is_some_and(|k| now.saturating_duration_since(k) < KILL_GUARD)
    }
}

struct Show {
    show: ShowId,
    alive: Arc<AtomicBool>,
    mixer: Mixer,
    sessions: Vec<Session>,
    index: HashMap<SessionId, usize>,
    /// Every session has an entry from `Add` on, so ticks never allocate for a newcomer.
    inputs: HashMap<SessionId, [f32; FRAME]>,
    /// Decoded feed-track frames: an entry exactly for each publishing session ([`feed`]).
    feeds: HashMap<SessionId, [f32; FRAME]>,
    out: HashMap<SessionId, [f32; 2 * FRAME]>,
    cmd_rx: Receiver<Cmd>,
    pkt_rx: Receiver<Packet>,
    pkt_tx: Sender<Packet>,
    env: MediaEnv,
    talking_dirty: bool,
    talking_sent: Option<Instant>,
    /// The live feeds may have changed since `FeedState` was last sent.
    feeds_dirty: bool,
    feeds_sent: Option<Instant>,
    /// Feeds with a publishing session, sorted.
    live: Vec<FeedId>,
    /// Every IFB with its talent member (current config).
    ifb_talents: Vec<(IfbId, MemberId)>,
    /// Members bound to a tally PIN (current config).
    pins: HashMap<MemberId, u32>,
    /// The show's latest tally feed message.
    tally: Option<TallyFeed>,
    /// A feed message, a join or a config change since `Tally` was last evaluated.
    tally_dirty: bool,
    tally_eval: Option<Instant>,
    /// Last call signal per member (spec 7 rate limit).
    signals: HashMap<MemberId, Instant>,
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
    voice_mid: Mid,
    feed_mid: Option<Mid>,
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

/// A refused mixer call as the client is told: `Busy` keeps its code, everything else is
/// `NotPermitted` with `what`.
fn refused(e: MixError, what: &str) -> ServerMsg {
    match e {
        MixError::Busy => ServerMsg::Error {
            code: ErrorCode::Busy,
            message: "another session publishes that feed".into(),
        },
        _ => not_permitted(what),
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
            let diag_ph: Vec<u64> = self
                .env
                .stats
                .phase_ns
                .iter()
                .map(|a| a.load(Ordering::Relaxed))
                .collect();
            let diag_late = input.saturating_duration_since(next_tick);
            self.tick(start);
            self.reap();
            let end = Instant::now();
            if end > next_tick + TICK {
                let ph: Vec<u64> = self
                    .env
                    .stats
                    .phase_ns
                    .iter()
                    .zip(&diag_ph)
                    .map(|(a, b)| (a.load(Ordering::Relaxed) - b) / 1000)
                    .collect();
                eprintln!(
                    "DIAG node overrun t={:.3}s wake_late={}us tick={}us decode={} mix={} encode={} send={} rest={} input={} par={} sessions={}",
                    diag_t(),
                    diag_late.as_micros(),
                    (end - start).as_micros(),
                    ph[0],
                    ph[1],
                    ph[2],
                    ph[3],
                    ph[4],
                    ph[5],
                    DIAG_PAR.with(|c| c.get()),
                    self.sessions.len()
                );
            }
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
                    Event::MediaAdded(m)
                        if m.kind == MediaKind::Audio
                            && s.feed.as_ref().is_none_or(|f| f.mid != m.mid) =>
                    {
                        s.mid = Some(m.mid);
                    }
                    Event::MediaData(d) => {
                        if d.data.is_empty() {
                            // RTP padding (Chrome probes with it when transport-cc is negotiated,
                            // interleaved with the frames at a talk onset): not audio, never
                            // decoded. Its sequence number is skipped by the jitter buffer, which
                            // sees the RTP time run on without a gap.
                            stats.padding_dropped.fetch_add(1, Ordering::Relaxed);
                            continue;
                        }
                        let seq = **d.seq_range.start() as u16;
                        // 48 kHz RTP time; the low 32 bits are the wire value.
                        let time = d.time.numer() as u32;
                        if let Some(f) = s.feed.as_mut().filter(|f| f.mid == d.mid) {
                            // The feed uplink: buffered only while the session publishes.
                            if let Some(input) = f.input.as_mut() {
                                stats.audio_packets.fetch_add(1, Ordering::Relaxed);
                                input.last_audio = Some(now);
                                input.jitter.push(seq, time, d.data);
                            }
                            continue;
                        }
                        if s.mid != Some(d.mid) {
                            continue;
                        }
                        stats.audio_packets.fetch_add(1, Ordering::Relaxed);
                        s.last_audio = Some(now);
                        s.jitter.push(seq, time, d.data);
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
        // Its feed (if it published one) is no longer live.
        self.sync_feeds(Instant::now());
    }

    /// Makes the feed inputs follow the mixer's publishers: a decoder, jitter buffer and feed
    /// input map entry for each publishing session, nothing for the rest. Marks `FeedState` for
    /// sending when the live feeds changed. A publisher whose decoder cannot be made stops
    /// publishing (logged).
    fn sync_feeds(&mut self, now: Instant) {
        let publishers = self.mixer.feed_publishers();
        let mut failed: Vec<SessionId> = Vec::new();
        for s in &mut self.sessions {
            let publishing = publishers.iter().any(|&(_, p)| p == s.id);
            let Some(track) = s.feed.as_mut() else {
                continue;
            };
            match (publishing, track.input.is_some()) {
                (true, false) => match FeedInput::new(now) {
                    Ok(input) => {
                        track.input = Some(Box::new(input));
                        self.feeds.insert(s.id, [0.0; FRAME]);
                    }
                    Err(e) => {
                        tracing::warn!(session = s.id, "feed decoder: {e}");
                        failed.push(s.id);
                    }
                },
                (false, true) => {
                    track.input = None;
                    self.feeds.remove(&s.id);
                }
                _ => {}
            }
        }
        for s in failed {
            self.stop_publishing(s);
        }
        // Belt and braces: never a feed input for a session that does not publish.
        self.feeds
            .retain(|id, _| publishers.iter().any(|&(_, p)| p == *id));
        let live: Vec<FeedId> = self
            .mixer
            .feed_publishers()
            .into_iter()
            .map(|(f, _)| f)
            .collect();
        if live != self.live {
            self.live = live;
            self.feeds_dirty = true;
        }
    }

    /// Stops `s` publishing whatever feed it publishes (its session stays).
    fn stop_publishing(&mut self, s: SessionId) {
        for (f, p) in self.mixer.feed_publishers() {
            if p == s {
                let _ = self.mixer.feed_publish(s, f, false);
            }
        }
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
        self.feeds.remove(&session);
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
                voice_mid,
                feed_mid,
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
                    voice_mid,
                    feed_mid,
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
                if self.press_guarded(session, action) {
                    return Flow::Go;
                }
                if self.mixer.key(session, channel, action).is_err() {
                    self.send(session, not_permitted("no talk permission on that channel"));
                }
                self.talking_dirty = true;
            }
            Cmd::AllTalk { session, action } => {
                if self.press_guarded(session, action) {
                    return Flow::Go;
                }
                if self.mixer.all_talk(session, action).is_err() {
                    self.send(session, not_permitted("no all-talk permission"));
                }
                self.talking_dirty = true;
            }
            Cmd::IfbKey {
                session,
                ifb,
                action,
            } => {
                if self.press_guarded(session, action) {
                    return Flow::Go;
                }
                if self.mixer.ifb_key(session, ifb, action).is_err() {
                    self.send(session, not_permitted("no permission to key that IFB"));
                }
                self.talking_dirty = true;
            }
            Cmd::FeedListen {
                session,
                feed,
                on,
                level_db,
                pan,
            } => {
                if let Err(e) = self.mixer.feed_listen(session, feed, on, level_db, pan) {
                    self.send(session, refused(e, "no listen permission on that feed"));
                }
            }
            Cmd::FeedPublish { session, feed, on } => self.feed_publish(session, feed, on),
            Cmd::CallSignal { session, channel } => self.call_signal(session, channel),
            Cmd::MicKill { session, target } => self.mic_kill(session, target),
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
                if down && self.press_guarded(session, KeyAction::Down) {
                    return Flow::Go;
                }
                if let Err(e) = self.mixer.call_key(session, call, down) {
                    self.send(session, call_error(e));
                }
            }
            Cmd::ApplyConfig(cfg) => self.apply_config(&cfg),
            Cmd::Tally(feed) => {
                self.tally = feed;
                self.tally_dirty = true;
            }
            Cmd::Stop => return Flow::Stop,
        }
        Flow::Go
    }

    /// A Down or Latch from a session a mic kill landed on within [`KILL_GUARD`]: dropped (R28),
    /// so a press already in flight when the kill landed cannot undo it. Up and Unlatch pass.
    /// The dropped press is never silent: the session is sent `MicKilled` again, so its panel
    /// clears the key it just showed pressed.
    fn press_guarded(&mut self, session: SessionId, action: KeyAction) -> bool {
        if !matches!(action, KeyAction::Down | KeyAction::Latch) {
            return false;
        }
        let Some(by) = self
            .index
            .get(&session)
            .map(|&i| &self.sessions[i])
            .filter(|s| s.kill_guarded(Instant::now()))
            .map(|s| s.killed_by)
        else {
            return false;
        };
        tracing::debug!(session, "press dropped inside the mic-kill guard");
        self.send(session, ServerMsg::MicKilled { session, by });
        true
    }

    fn feed_publish(&mut self, session: SessionId, feed: FeedId, on: bool) {
        let Some(&i) = self.index.get(&session) else {
            return;
        };
        if on && self.sessions[i].feed.is_none() {
            self.send(
                session,
                not_permitted("no feed track in this session's offer"),
            );
            return;
        }
        match self.mixer.feed_publish(session, feed, on) {
            Ok(()) => self.sync_feeds(Instant::now()),
            Err(e) => self.send(session, refused(e, "no permission to publish that feed")),
        }
    }

    /// Spec 7: flashes `channel` on every panel whose member may listen to it, at most once per
    /// [`CALL_SIGNAL_EVERY`] per member (R27: keyed by member, so another device of the same
    /// member is limited too).
    fn call_signal(&mut self, session: SessionId, channel: ChannelId) {
        let Some(&i) = self.index.get(&session) else {
            return;
        };
        let to = match self.mixer.call_signal(session, channel) {
            Ok(to) => to,
            Err(e) => {
                self.send(session, refused(e, "no talk permission on that channel"));
                return;
            }
        };
        let now = Instant::now();
        let member = &self.sessions[i].member;
        if self
            .signals
            .get(member)
            .is_some_and(|&t| now.saturating_duration_since(t) < CALL_SIGNAL_EVERY)
        {
            self.send(
                session,
                ServerMsg::Error {
                    code: ErrorCode::RateLimited,
                    message: "one call signal every 3 s".into(),
                },
            );
            return;
        }
        self.signals.insert(member.clone(), now);
        for r in to {
            self.send(
                r,
                ServerMsg::CallSignal {
                    channel,
                    from: session,
                },
            );
        }
    }

    /// Spec 7 remote mic kill: the target's keys drop and it is held muted, never disconnected.
    /// Every session is told (`MicKilled`, so the target's panel clears its keys too), and the
    /// target's presses are dropped for [`KILL_GUARD`] (R28).
    fn mic_kill(&mut self, session: SessionId, target: SessionId) {
        if let Err(e) = self.mixer.mic_kill(session, target) {
            self.send(session, refused(e, "mic kill not permitted"));
            return;
        }
        if let Some(&i) = self.index.get(&target) {
            self.sessions[i].killed_at = Some(Instant::now());
            self.sessions[i].killed_by = session;
        }
        self.talking_dirty = true;
        let ids: Vec<SessionId> = self.sessions.iter().map(|s| s.id).collect();
        for id in ids {
            self.send(
                id,
                ServerMsg::MicKilled {
                    session: target,
                    by: session,
                },
            );
        }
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
            voice_mid,
            feed_mid,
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
        let mut s = Session {
            id: session,
            member: member.clone(),
            rtc,
            mid: Some(voice_mid),
            feed: feed_mid.map(FeedTrack::new),
            pt: None,
            connected: false,
            connected_at: None,
            failed: false,
            joined: Instant::now(),
            next_timeout: Instant::now(),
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
            channels: Vec::new(),
            talking: Vec::new(),
            ifbs: Vec::new(),
            talking_ifbs: Vec::new(),
            feed_ids: Vec::new(),
            feed_live: Vec::new(),
            reply: None,
            reply_sent: None,
            killed_at: None,
            killed_by: 0,
            tally_sent: None,
        };
        s.set_view(&view, &self.ifb_talents);
        let welcome = ServerMsg::Welcome {
            session,
            member,
            sdp_answer,
            show: view,
        };
        if s.out.try_send(Outbound::Msg(welcome)).is_err() {
            self.mixer.remove_session(session);
            return Err(ErrorCode::Internal);
        }
        let now = Instant::now();
        s.joined = now;
        s.next_timeout = now;
        self.index.insert(session, self.sessions.len());
        self.sessions.push(s);
        // Carried review item: the tick never allocates for a newcomer.
        self.inputs.insert(session, [0.0; FRAME]);
        self.out.insert(session, [0.0; 2 * FRAME]);
        self.env.demux.add(ufrag, session, self.pkt_tx.clone());
        self.talking_dirty = true;
        // A newcomer learns which of its feeds are live already, and its tally.
        self.feeds_dirty = true;
        self.tally_dirty = true;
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
        self.ifb_talents = ifb_talents(cfg);
        self.pins = tally_pins(cfg);
        self.tally_dirty = true;
        self.signals
            .retain(|m, _| cfg.members.iter().any(|c| &c.id == m));
        let ids: Vec<SessionId> = self.sessions.iter().map(|s| s.id).collect();
        for id in ids {
            if let Some(view) = self.mixer.view(id) {
                let i = self.index[&id];
                self.sessions[i].set_view(&view, &self.ifb_talents);
                self.send(id, ServerMsg::Config { show: view });
            }
        }
        // Revoked publish permissions stopped feeds inside the mixer.
        self.sync_feeds(Instant::now());
        self.talking_dirty = true;
        self.feeds_dirty = true;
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
            // The feed uplink, only while publishing (its input exists exactly then).
            if let Some(input) = s.feed.as_mut().and_then(|f| f.input.as_mut())
                && let Some(pcm) = self.feeds.get_mut(&s.id)
            {
                let play = input.jitter.tick();
                if codec::decode(&mut input.dec, &play, pcm) != codec::Decoded::Silence {
                    stats.decoded.fetch_add(1, Ordering::Relaxed);
                }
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
        DIAG_PAR.with(|c| c.set(jobs >= PAR_MIN));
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
        let mut stalled: Vec<SessionId> = Vec::new();
        for s in &self.sessions {
            // Review Focus 2: a feed uplink with no audio for 3 s stops publishing; the session
            // stays (its voice m-line and keys are another matter, below).
            if let Some(input) = s.feed.as_ref().and_then(|f| f.input.as_ref())
                && input.stalled(s.connected_at, now)
            {
                tracing::info!(session = s.id, "feed uplink silent for 3 s; feed stopped");
                stalled.push(s.id);
            }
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
        if !stalled.is_empty() {
            for s in stalled {
                self.stop_publishing(s);
            }
            self.sync_feeds(now);
        }
        if !self.dropped.is_empty() {
            self.reap();
        }

        // 6. Status: Talking, FeedState, ReplyTarget, Tally.
        self.status(now);
        stats.add_phase(Phase::Rest, t);
    }

    /// Sends what changed, filtered to what each member may see: `Talking` (channels in its view;
    /// IFBs it may key or is the talent of) and `FeedState` (feeds in its view), each at most every
    /// [`TALKING_EVERY`] per show; `ReplyTarget` at most every [`TALKING_EVERY`] per session;
    /// `Tally` on change, every session evaluated on each feed message, join or config change and
    /// at least every [`TALKING_EVERY`] (so a feed going stale shows `NoSignal` on time).
    fn status(&mut self, now: Instant) {
        let due =
            |sent: Option<Instant>| sent.is_none_or(|t| now.duration_since(t) >= TALKING_EVERY);
        let mut sends: Vec<(SessionId, ServerMsg)> = Vec::new();
        if self.talking_dirty && due(self.talking_sent) {
            self.talking_dirty = false;
            self.talking_sent = Some(now);
            let all = self.mixer.talking();
            for s in &mut self.sessions {
                let channels: Vec<(ChannelId, Vec<SessionId>)> = all
                    .channels
                    .iter()
                    .filter(|(c, _)| s.channels.contains(c))
                    .cloned()
                    .collect();
                let ifbs: Vec<(IfbId, Vec<SessionId>)> = all
                    .ifbs
                    .iter()
                    .filter(|(i, _)| s.ifbs.contains(i))
                    .cloned()
                    .collect();
                if channels != s.talking || ifbs != s.talking_ifbs {
                    s.talking = channels.clone();
                    s.talking_ifbs = ifbs.clone();
                    sends.push((s.id, ServerMsg::Talking { channels, ifbs }));
                }
            }
        }
        if self.feeds_dirty && due(self.feeds_sent) {
            self.feeds_dirty = false;
            self.feeds_sent = Some(now);
            for s in &mut self.sessions {
                let live: Vec<FeedId> = self
                    .live
                    .iter()
                    .copied()
                    .filter(|f| s.feed_ids.contains(f))
                    .collect();
                if live != s.feed_live {
                    s.feed_live = live.clone();
                    sends.push((s.id, ServerMsg::FeedState { live }));
                }
            }
        }
        for s in &mut self.sessions {
            if !due(s.reply_sent) {
                continue;
            }
            let target = self.mixer.reply_target(s.id);
            if target != s.reply {
                s.reply = target.clone();
                s.reply_sent = Some(now);
                sends.push((s.id, ServerMsg::ReplyTarget { target }));
            }
        }
        if self.tally_dirty || due(self.tally_eval) {
            self.tally_dirty = false;
            self.tally_eval = Some(now);
            for s in &mut self.sessions {
                let state = self
                    .pins
                    .get(&s.member)
                    .map(|&pin| tally_state(self.tally.as_ref(), pin, now));
                if s.tally_sent != Some(state) {
                    s.tally_sent = Some(state);
                    sends.push((s.id, ServerMsg::Tally { state }));
                }
            }
        }
        for (id, m) in sends {
            self.send(id, m);
        }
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
