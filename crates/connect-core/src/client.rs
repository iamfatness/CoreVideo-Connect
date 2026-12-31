//! `ConnectClient`, the object the native apps drive (plan Task 6, "UniFFI surface" in Shared
//! interfaces): placement through the Worker, the session, the panel model over it, and reconnect.
//!
//! One tokio runtime per client (2 workers, `cc-client`) runs one client task that owns the
//! [`PanelState`] and the live [`Session`]. Operator input ([`PanelInput`]) and session events go
//! through [`reduce`]; what changed goes to the node ([`outbound`]) and to the local talk gate
//! ([`tx_enabled`] -> `Session::set_tx`); the snapshot goes to the listener at most every 33 ms. The
//! listener is called only from that task (never from the IO callbacks or the real-time threads).
//!
//! The [`AudioPipe`] is owned by the client for its whole life and moved into each session
//! (decision 16); its device ends sit behind the one [`AudioPort`] the app's audio unit drives, so
//! reconnects and route rebuilds never change what the device holds.
//!
//! Reconnect: a session close (`WsClosed`, `MediaLost`) or a network change (debounced 1 s,
//! ignored while not live) places again through the same path (guest rejoin credential, or the app
//! session) and joins; failed tries back off 0.5, 1, 2, 4, then 5 s, and after 180 s the client
//! gives up (`GaveUp`). A node answering `Draining` is replaced once per try. Media that cannot
//! connect (`MediaTimeout`) stops with `MediaBlocked`, never retried. After the new `Welcome` the
//! panel keeps the listens (on and level) and feed listens it held, and tells the node; keys never
//! survive a reconnect. A lost audio route or an interruption releases every key; during an
//! interruption the panel is listen-only.
//!
//! Probe mode (Task 12, [`crate::probe`]): `probe_start` releases every key, replaces the capture
//! with the chirp probe (the mic is never sent: the uplink sends only probe frames while it is on)
//! and records the output; once the capture is the probe it latches talk on the chosen channel
//! only (again after a reconnect; never after a route loss, an interruption or a mic kill), and
//! refuses every other key. `probe_stop` (or leaving) releases every key, then gives the capture
//! back to the mic; the latch never outlives probe mode.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use connect_proto::{ClientMsg, ErrorCode};
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use url::Url;

use crate::api::{GIVE_UP, PlaceError, PlaceStatus, Worker};
use crate::audio::ffi::{self, CcAudio};
use crate::audio::{AudioPipe, Ear, JitterConfig, ProbeSwitch, ProbeTap};
use crate::panel::{
    Mic, PanelEvent, PanelInput, PanelSnapshot, PanelState, Talk, outbound, reduce, ringing_from,
    snapshot, tx_enabled,
};
use crate::probe::{ProbeFeed, ProbeReport, ProbeRun};
use crate::session::{JoinError, MediaOptions, MediaPath, Session, SessionEvent, TestNet, Welcome};

/// The listener sees a new snapshot at most this often.
const SNAPSHOT_EVERY: Duration = Duration::from_millis(33);
/// A snapshot is recomputed at least this often (ring timeout, signal flash) even with no event.
const SNAPSHOT_REFRESH_TICKS: u32 = 8;
/// Network changes within this long of the first one cause one rejoin.
const NETWORK_DEBOUNCE: Duration = Duration::from_secs(1);
/// Wait before the next try after a failed one: 0.5, 1, 2, 4, then 5 s.
const BACKOFF_MS: [u64; 5] = [500, 1000, 2000, 4000, 5000];

/// The audio route the app's audio session reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Route {
    /// Wired headset, headphones, USB audio, line out.
    Headset,
    /// Built-in receiver or speaker.
    Speaker,
    Bluetooth,
}

impl Route {
    fn name(self) -> &'static str {
        match self {
            Route::Headset => "headset",
            Route::Speaker => "speaker",
            Route::Bluetooth => "bluetooth",
        }
    }

    fn cc(self) -> u32 {
        match self {
            Route::Headset => ffi::CC_ROUTE_HEADSET,
            Route::Speaker => ffi::CC_ROUTE_SPEAKER,
            Route::Bluetooth => ffi::CC_ROUTE_BLUETOOTH,
        }
    }
}

/// The network path the OS reports (`NWPathMonitor`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum NetworkKind {
    Wired,
    WiFi,
    Cellular,
    Other,
}

impl NetworkKind {
    fn name(self) -> &'static str {
        match self {
            NetworkKind::Wired => "wired",
            NetworkKind::WiFi => "wifi",
            NetworkKind::Cellular => "cellular",
            NetworkKind::Other => "other",
        }
    }
}

fn path_name(p: Option<MediaPath>) -> &'static str {
    match p {
        Some(MediaPath::Direct) => "direct",
        Some(MediaPath::RelayUdp) => "relay-udp",
        Some(MediaPath::RelayTcp) => "relay-tcp",
        Some(MediaPath::RelayTls) => "relay-tls",
        None => "",
    }
}

/// Why the client stopped. The client is idle afterwards and a new `join_*` starts over; the app
/// shows the reason and offers what fits. `NameRefused` is the one a guest fixes in place (web:
/// back to the join form with the name marked): ask for another name and call `join_guest` again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum StopReason {
    /// `leave()`.
    Left,
    /// The app session is gone (401): sign in again.
    SignedOut,
    /// Not (or no longer) on the show's crew.
    NotOnShow,
    /// Outside the show's join window, or its node did not start within 180 s.
    NotOpen,
    AtCapacity,
    /// The guest link is unknown, revoked, expired or used up (or its origin is not https).
    LinkInvalid,
    /// The Worker refused the guest's name (empty or not allowed once normalized): join again
    /// with another name. Never on a reconnect (that rejoins with the credential, not the name).
    NameRefused,
    /// The node speaks a newer protocol: update the app.
    UpdateRequired,
    ServerError,
    /// Reconnecting did not succeed within 180 s.
    GaveUp,
    /// Media could not connect by any path (UDP and every TURN relay blocked).
    MediaBlocked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ClientState {
    /// Asking the Worker for a node.
    Placing,
    /// The show's node is starting; the Worker is asked again in `retry_after_s`.
    Starting {
        retry_after_s: u32,
    },
    /// Joining the node (control, then media).
    Connecting,
    Live {
        path: MediaPath,
    },
    /// Connection lost (or the network changed): placing and joining again; `attempt` from 1.
    Reconnecting {
        attempt: u32,
    },
    Stopped {
        reason: StopReason,
    },
}

/// What the app hears from the client. Called from the client task only (a `cc-client` thread):
/// never from the audio IO callbacks or the core's real-time threads. Return quickly.
#[uniffi::export(with_foreign)]
pub trait ClientListener: Send + Sync {
    fn on_state(&self, state: ClientState);
    /// Coalesced: at most one every 33 ms, only when it changed.
    fn on_panel(&self, panel: PanelSnapshot);
    /// A guest join minted a rejoin credential for `code`: keep it (Keychain) and pass it to the
    /// next `join_guest` with that code.
    fn on_rejoin(&self, code: String, rejoin: String);
}

/// The audio device's handle into the core: `raw()` is the `CcAudio *` the C IO callbacks pass to
/// `cc_audio_*`. The same object (and pointer) for the client's whole life; valid while any
/// reference to it lives.
#[derive(uniffi::Object)]
pub struct AudioPort {
    ptr: *mut CcAudio,
}

// SAFETY: the pointer is owned here and freed only on drop. `CcAudio`'s ends are each driven by
// one device callback at a time (the C ABI's contract) and its setters touch only atomics.
unsafe impl Send for AudioPort {}
unsafe impl Sync for AudioPort {}

impl AudioPort {
    fn new(cc: Box<CcAudio>) -> AudioPort {
        AudioPort {
            ptr: Box::into_raw(cc),
        }
    }
}

#[uniffi::export]
impl AudioPort {
    /// `CcAudio *` as an integer, for the C callbacks.
    pub fn raw(&self) -> u64 {
        self.ptr as usize as u64
    }
}

impl Drop for AudioPort {
    fn drop(&mut self) {
        // SAFETY: from `Box::into_raw` in `new`, freed only here.
        drop(unsafe { Box::from_raw(self.ptr) });
    }
}

/// Test-only knobs (`#[doc(hidden)]`): network conditions and the media connect window.
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct ClientOptions {
    pub test_net: TestNet,
    pub connect_window: Duration,
    /// Reconnecting gives up after this long (180 s).
    pub give_up: Duration,
}

impl Default for ClientOptions {
    fn default() -> Self {
        ClientOptions {
            test_net: TestNet::None,
            connect_window: MediaOptions::default().connect_window,
            give_up: GIVE_UP,
        }
    }
}

/// What tests can read of the client (`#[doc(hidden)]`).
#[derive(Default)]
struct TestView {
    jitter: Mutex<Option<JitterConfig>>,
    /// Overrides `ClientOptions::test_net` from the next try on.
    net: Mutex<Option<TestNet>>,
    tx: AtomicBool,
    live_floor: AtomicU32,
}

#[derive(Clone)]
enum Target {
    Guest {
        code: String,
        name: String,
        rejoin: Option<String>,
    },
    SignedIn {
        app_session: String,
        show: String,
    },
}

enum Cmd {
    Join(Target),
    Input(PanelInput),
    Ear(Ear),
    Sidetone(Option<f32>),
    Mic(bool),
    Network(NetworkKind),
    NetworkChanged,
    Interrupted(bool),
    Route { route: Route, lost: bool },
    Leave,
    ProbeStart(Option<u16>),
    ProbeStop,
}

/// The probe tap while no probe runs, or the run holding it.
#[derive(Default)]
struct ProbeHome {
    tap: Option<ProbeTap>,
    run: Option<ProbeRun>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(uniffi::Object)]
pub struct ConnectClient {
    cmds: UnboundedSender<Cmd>,
    port: Arc<AudioPort>,
    view: Arc<TestView>,
    probe: Arc<Mutex<ProbeHome>>,
    rt: Option<tokio::runtime::Runtime>,
}

#[uniffi::export]
impl ConnectClient {
    /// A client for the Connect Worker at `origin` (`https://connect.corevideo.io`).
    #[uniffi::constructor]
    pub fn new(origin: String, listener: Arc<dyn ClientListener>) -> Arc<Self> {
        Self::with_options(origin, listener, ClientOptions::default())
    }

    /// Joins through a guest link's code. `rejoin` is the credential `on_rejoin` gave for this
    /// code (rejoins without spending a use). Ignored while joining or live.
    pub fn join_guest(&self, code: String, name: String, rejoin: Option<String>) {
        self.cmd(Cmd::Join(Target::Guest { code, name, rejoin }));
    }

    /// Joins `show` with the app session. Ignored while joining or live.
    pub fn join_signed_in(&self, app_session: String, show: String) {
        self.cmd(Cmd::Join(Target::SignedIn { app_session, show }));
    }

    /// An operator event (its time is taken here).
    pub fn input(&self, e: PanelInput) {
        self.cmd(Cmd::Input(e));
    }

    pub fn set_ear(&self, ear: Ear) {
        self.cmd(Cmd::Ear(ear));
    }

    /// Sidetone level (None = off); the audio path applies it on headset routes only.
    pub fn set_sidetone_db(&self, db: Option<f32>) {
        self.cmd(Cmd::Sidetone(db));
    }

    /// Whether the mic may be used (permission granted, input present); false = listen-only and
    /// every key released.
    pub fn set_mic(&self, available: bool) {
        self.cmd(Cmd::Mic(available));
    }

    /// The network path kind (sets the jitter floor of the next session); also a network change.
    pub fn set_network(&self, kind: NetworkKind) {
        self.cmd(Cmd::Network(kind));
    }

    /// The network path changed: rejoin (changes within 1 s give one rejoin; ignored unless live).
    pub fn network_changed(&self) {
        self.cmd(Cmd::NetworkChanged);
    }

    /// An audio session interruption began (every key released, listen-only) or ended.
    pub fn audio_interrupted(&self, began: bool) {
        self.cmd(Cmd::Interrupted(began));
    }

    /// The audio route is now `route`; `lost_previous` (headset unplugged, Bluetooth dropped)
    /// releases every key.
    pub fn route_changed(&self, route: Route, lost_previous: bool) {
        // SAFETY: the port's pointer lives as long as `self.port`; the setter is atomics only.
        unsafe { ffi::cc_audio_set_route(self.port.ptr, route.cc()) };
        self.cmd(Cmd::Route {
            route,
            lost: lost_previous,
        });
    }

    /// The device handle: the same object for the client's whole life.
    pub fn audio_port(&self) -> Arc<AudioPort> {
        self.port.clone()
    }

    /// Releases every key and leaves (`Stopped { Left }`).
    pub fn leave(&self) {
        self.cmd(Cmd::Leave);
    }

    /// Probe mode (Task 12): every key off, the capture replaced by the chirp probe (the mic is
    /// never sent), the output recorded for the report; `talk_channel` is latched once the
    /// capture is the probe, and every other key is refused. Only while live; ignored while a
    /// probe runs or its report has not been taken.
    pub fn probe_start(&self, talk_channel: Option<u16>) {
        self.cmd(Cmd::ProbeStart(talk_channel));
    }

    /// Leaves probe mode (the probe's key off, then the mic back on the capture) and returns the
    /// run's report; None when no probe ran. Blocks while the last ~4 s of output are searched.
    pub fn probe_stop(&self) -> Option<ProbeReport> {
        let run = lock(&self.probe).run.take();
        self.cmd(Cmd::ProbeStop);
        let (tap, report) = run?.finish();
        if let Some(t) = tap {
            lock(&self.probe).tap = Some(t);
        }
        report
    }
}

impl ConnectClient {
    fn cmd(&self, c: Cmd) {
        let _ = self.cmds.send(c);
    }

    /// [`ConnectClient::new`] with test-only options.
    #[doc(hidden)]
    pub fn with_options(
        origin: String,
        listener: Arc<dyn ClientListener>,
        opts: ClientOptions,
    ) -> Arc<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("cc-client")
            .enable_all()
            .build()
            .unwrap_or_else(|e| panic!("start the client runtime: {e}"));
        let (pipe, capture, render, tap) = AudioPipe::with_tap(JitterConfig::DEFAULT);
        let port = Arc::new(AudioPort::new(CcAudio::new(capture, render)));
        let view = Arc::new(TestView::default());
        let switch = tap.switch();
        let probe = Arc::new(Mutex::new(ProbeHome {
            tap: Some(tap),
            run: None,
        }));
        let (cmds, cmd_rx) = unbounded_channel();
        let (up, up_rx) = unbounded_channel();
        let origin = Url::parse(origin.trim()).map_err(|_| PlaceError::InsecureOrigin);
        let task = ClientTask {
            listener,
            origin,
            opts,
            view: view.clone(),
            up,
            pipe: Some(pipe),
            phase: Phase::Idle,
            target: None,
            pending: None,
            id: 0,
            panel: None,
            mic_ok: true,
            interrupted: false,
            ear: Ear::Both,
            sidetone: None,
            network: NetworkKind::Other,
            route: Route::Speaker,
            jitter: Arc::new(Mutex::new(JitterConfig::DEFAULT)),
            epoch: Instant::now(),
            debounce: None,
            dirty: false,
            ticks: 0,
            shown: None,
            state: None,
            ring_on: false,
            broken: false,
            probe: probe.clone(),
            switch,
            probing: None,
        };
        rt.spawn(task.run(cmd_rx, up_rx));
        Arc::new(ConnectClient {
            cmds,
            port,
            view,
            probe,
            rt: Some(rt),
        })
    }

    /// Test only: the jitter config the last join used.
    #[doc(hidden)]
    pub fn test_jitter(&self) -> Option<JitterConfig> {
        *self
            .view
            .jitter
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Test only: the live session's jitter floor (ms), None when not live.
    #[doc(hidden)]
    pub fn test_live_jitter_floor_ms(&self) -> Option<u32> {
        let v = self.view.live_floor.load(Ordering::Acquire);
        (v != 0).then_some(v)
    }

    /// Test only: network conditions for every try from now on (overrides the options').
    #[doc(hidden)]
    pub fn set_test_net(&self, net: TestNet) {
        *self.view.net.lock().unwrap_or_else(PoisonError::into_inner) = Some(net);
    }

    /// Test only: the local talk gate as the client last set it.
    #[doc(hidden)]
    pub fn test_tx(&self) -> bool {
        self.view.tx.load(Ordering::Acquire)
    }

    /// Test only: a probe is running (started and not yet stopped).
    #[doc(hidden)]
    pub fn test_probing(&self) -> bool {
        lock(&self.probe).run.is_some()
    }
}

impl Drop for ConnectClient {
    fn drop(&mut self) {
        // A live session is closed by its own drop when the task goes.
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
    }
}

/// The pipe, or the session holding it (closed first). Moved once per attempt; the pipe goes by
/// value as `Session::join` takes it (decision 16).
#[allow(clippy::large_enum_variant)]
enum Hand {
    Pipe(AudioPipe),
    Session(Box<Session>),
}

enum Outcome {
    Live(Box<Session>, Receiver<SessionEvent>),
    Stopped(StopReason, AudioPipe),
    Cancelled(AudioPipe),
    /// The pipe was lost to a panic in `Session::join` or `close`.
    Broken,
}

enum Up {
    State(u64, ClientState),
    Rejoin(u64, String, String),
    Done(u64, Outcome),
    Event(u64, SessionEvent),
    PipeBack(AudioPipe),
    /// A session close panicked: its pipe is lost.
    PipeLost,
}

enum Phase {
    Idle,
    Attempting { id: u64, cancel: Arc<Cancel> },
    Live { id: u64, session: Box<Session> },
    Stopped,
}

/// Shared by the client task and one attempt: its cancel, and whether the network changed while
/// it ran.
#[derive(Default)]
struct Cancel {
    flag: AtomicBool,
    notify: Notify,
    net_changed: AtomicBool,
}

impl Cancel {
    fn cancel(&self) {
        self.flag.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }
    fn is(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }
    /// Runs `f` unless cancelled first (None).
    async fn race<T>(&self, f: impl std::future::Future<Output = T>) -> Option<T> {
        let notified = self.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if self.is() {
            return None;
        }
        tokio::select! {
            v = f => Some(v),
            _ = notified => None,
        }
    }
}

async fn close_blocking(s: Box<Session>) -> Option<AudioPipe> {
    tokio::task::spawn_blocking(move || s.close()).await.ok()
}

struct ClientTask {
    listener: Arc<dyn ClientListener>,
    origin: Result<Url, PlaceError>,
    opts: ClientOptions,
    view: Arc<TestView>,
    up: UnboundedSender<Up>,
    /// Home while no session or join holds it.
    pipe: Option<AudioPipe>,
    phase: Phase,
    target: Option<Target>,
    /// A join asked for while the pipe was still on its way back.
    pending: Option<Target>,
    id: u64,
    /// The panel: live, or (link lost) held through a reconnect.
    panel: Option<PanelState>,
    mic_ok: bool,
    interrupted: bool,
    ear: Ear,
    sidetone: Option<f32>,
    network: NetworkKind,
    route: Route,
    jitter: Arc<Mutex<JitterConfig>>,
    epoch: Instant,
    debounce: Option<tokio::time::Instant>,
    dirty: bool,
    ticks: u32,
    shown: Option<PanelSnapshot>,
    state: Option<ClientState>,
    ring_on: bool,
    /// The pipe was lost to a panic: no join can run again.
    broken: bool,
    probe: Arc<Mutex<ProbeHome>>,
    switch: ProbeSwitch,
    probing: Option<ProbeMode>,
}

/// Probe mode as the client task runs it.
struct ProbeMode {
    channel: Option<u16>,
    generation: u32,
    /// Latch `channel` once the capture is the probe (set at the start and by every `Live`).
    latch_pending: bool,
    feed: Arc<Mutex<ProbeFeed>>,
}

/// Inputs refused in probe mode: anything that could key the member (the probe's own latch is the
/// client's).
fn keys_on(i: &PanelInput) -> bool {
    use PanelInput as I;
    matches!(
        i,
        I::Press { .. }
            | I::Latch { .. }
            | I::IfbPress { .. }
            | I::IfbLatch { .. }
            | I::AllPress
            | I::AllLatch
            | I::ReplyPress
            | I::CallPress { .. }
            | I::CallStart { .. }
            | I::CallAnswer { .. }
            | I::FeedPublish { .. }
    )
}

impl ClientTask {
    async fn run(mut self, mut cmds: UnboundedReceiver<Cmd>, mut up: UnboundedReceiver<Up>) {
        let mut tick = tokio::time::interval(SNAPSHOT_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let debounce = self.debounce;
            tokio::select! {
                c = cmds.recv() => match c {
                    Some(c) => self.cmd(c),
                    // The client is gone; a live session closes on drop.
                    None => break,
                },
                Some(u) = up.recv() => self.up(u),
                _ = async {
                    match debounce {
                        Some(t) => tokio::time::sleep_until(t).await,
                        None => std::future::pending().await,
                    }
                } => {
                    self.debounce = None;
                    self.rejoin();
                }
                _ = tick.tick() => self.tick(),
            }
        }
    }

    fn now_ms(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64() * 1000.0
    }

    fn emit(&mut self, s: ClientState) {
        if self.state != Some(s) {
            self.state = Some(s);
            self.listener.on_state(s);
        }
    }

    fn mic(&self) -> Mic {
        if self.mic_ok && !self.interrupted {
            Mic::Ok
        } else {
            Mic::Missing
        }
    }

    /// Owner 2026-12-25: the wired floor only on a wired network with a wired route.
    fn update_jitter(&self) {
        let cfg = if self.network == NetworkKind::Wired && self.route == Route::Headset {
            JitterConfig::WIRED
        } else {
            JitterConfig::DEFAULT
        };
        *self.jitter.lock().unwrap_or_else(PoisonError::into_inner) = cfg;
    }

    fn session(&self) -> Option<&Session> {
        match &self.phase {
            Phase::Live { session, .. } => Some(session),
            _ => None,
        }
    }

    fn set_tx(&self, on: bool) {
        if let Some(s) = self.session() {
            s.set_tx(on);
        }
        self.view.tx.store(on, Ordering::Release);
    }

    fn cmd(&mut self, c: Cmd) {
        match c {
            Cmd::Join(t) => self.join(t),
            Cmd::Input(i) => {
                if self.probing.is_some() && keys_on(&i) {
                    return;
                }
                let at = self.now_ms();
                self.apply(PanelEvent::input(i, at));
            }
            Cmd::Ear(e) => {
                self.ear = e;
                if let Some(s) = self.session() {
                    s.set_ear(e);
                }
            }
            Cmd::Sidetone(db) => {
                self.sidetone = db;
                if let Some(s) = self.session() {
                    s.set_sidetone_db(db);
                }
            }
            Cmd::Mic(ok) => {
                self.mic_ok = ok;
                self.apply(PanelEvent::Mic {
                    ok: self.mic() == Mic::Ok,
                });
            }
            Cmd::Interrupted(began) => {
                self.interrupted = began;
                if began {
                    self.apply(PanelEvent::RouteLost);
                }
                self.apply(PanelEvent::Mic {
                    ok: self.mic() == Mic::Ok,
                });
            }
            Cmd::Route { route, lost } => {
                self.route = route;
                self.update_jitter();
                // Off a wired headset mid-session: the floor goes up now, not at the next join
                // (Review Focus 2). Never lowered mid-session.
                if route != Route::Headset
                    && let Some(s) = self.session()
                {
                    s.raise_jitter_floor(JitterConfig::DEFAULT.min_ms);
                }
                if lost {
                    self.apply(PanelEvent::RouteLost);
                }
            }
            Cmd::Network(kind) => {
                self.network = kind;
                self.update_jitter();
                self.network_changed();
            }
            Cmd::NetworkChanged => self.network_changed(),
            Cmd::Leave => self.leave(),
            Cmd::ProbeStart(ch) => self.probe_start(ch),
            Cmd::ProbeStop => self.probe_stop(),
        }
    }

    fn probe_feed(&self) -> ProbeFeed {
        let s = self.session();
        ProbeFeed {
            clock: s.map(Session::node_clock),
            route: self.route.name().into(),
            network: self.network.name().into(),
            media_path: path_name(s.and_then(Session::media_path)).into(),
        }
    }

    fn probe_start(&mut self, channel: Option<u16>) {
        if self.probing.is_some() || self.session().is_none() {
            return;
        }
        let home = self.probe.clone();
        let mut home = lock(&home);
        if home.run.is_some() {
            return;
        }
        let Some(tap) = home.tap.take() else {
            return;
        };
        // Every key off before the capture changes hands.
        self.apply(PanelEvent::ReleaseAll);
        let run = ProbeRun::start(tap, self.probe_feed());
        self.probing = Some(ProbeMode {
            channel,
            generation: run.generation,
            latch_pending: channel.is_some(),
            feed: run.feed.clone(),
        });
        home.run = Some(run);
    }

    /// Out of probe mode: every key off (the probe's latch), then the mic back on the capture.
    fn probe_off(&mut self) {
        if let Some(p) = self.probing.take() {
            self.apply(PanelEvent::ReleaseAll);
            self.set_tx(false);
            self.switch.release(p.generation);
        }
    }

    /// Out of probe mode with the session going: the mic back on the capture.
    fn probe_release(&mut self) {
        if let Some(p) = self.probing.take() {
            self.switch.release(p.generation);
        }
    }

    fn probe_stop(&mut self) {
        self.probe_off();
        // A run started after `probe_stop` looked (its start was still queued) stops too.
        let stale = lock(&self.probe).run.take();
        if let Some(run) = stale {
            let (tap, _) = run.finish();
            if let Some(t) = tap {
                lock(&self.probe).tap = Some(t);
            }
        }
    }

    /// Each tick in probe mode: the feed, and the latch once the capture is the probe.
    fn probe_tick(&mut self) {
        let Some(p) = &self.probing else {
            return;
        };
        if self.session().is_some() {
            let f = self.probe_feed();
            *lock(&p.feed) = f;
        }
        let Some(ch) = p.channel else {
            return;
        };
        if !p.latch_pending
            || self.session().is_none()
            || self.mic() != Mic::Ok
            || !self.switch.generating(p.generation)
        {
            return;
        }
        if let Some(p) = &mut self.probing {
            p.latch_pending = false;
        }
        let latched = self
            .panel
            .as_ref()
            .is_some_and(|s| s.talk.get(&ch) == Some(&Talk::Latched));
        if !latched {
            self.apply(PanelEvent::Latch { channel: ch });
        }
    }

    fn network_changed(&mut self) {
        match &self.phase {
            Phase::Live { .. } if self.debounce.is_none() => {
                self.debounce = Some(tokio::time::Instant::now() + NETWORK_DEBOUNCE);
            }
            // No rejoin while one runs; the attempt only notes it (a reconnect's media timeout
            // after a change is retried once).
            Phase::Attempting { cancel, .. } => cancel.net_changed.store(true, Ordering::Release),
            _ => {}
        }
    }

    fn join(&mut self, t: Target) {
        if matches!(self.phase, Phase::Attempting { .. } | Phase::Live { .. }) {
            return;
        }
        if self.broken {
            self.state = None;
            self.emit(ClientState::Stopped {
                reason: StopReason::ServerError,
            });
            return;
        }
        self.target = Some(t.clone());
        self.panel = None;
        self.shown = None;
        self.state = None;
        match self.pipe.take() {
            Some(p) => self.start(Hand::Pipe(p), false),
            None => self.pending = Some(t),
        }
    }

    fn leave(&mut self) {
        self.pending = None;
        self.debounce = None;
        self.interruption_ends_with_the_show();
        match &self.phase {
            Phase::Idle | Phase::Stopped => {
                self.probe_release();
                return;
            }
            // Every key off at the node before the socket closes.
            Phase::Live { .. } => self.apply(PanelEvent::ReleaseAll),
            Phase::Attempting { cancel, .. } => cancel.cancel(),
        }
        self.set_tx(false);
        // Every key off first, then the mic back on the capture.
        self.probe_release();
        if let Phase::Live { session, .. } = std::mem::replace(&mut self.phase, Phase::Stopped) {
            self.close(session);
        }
        self.panel = None;
        self.emit(ClientState::Stopped {
            reason: StopReason::Left,
        });
    }

    /// Final review I1: an interruption belongs to the show it was reported in. The app's audio
    /// stops with the show and never reports the end of an interruption it is no longer in, so a
    /// flag kept past the show would leave the next join listen-only with no way back. Cleared when
    /// the show ends, never at the join: `JoinFlow` starts the audio before it joins, and a start
    /// refused because a call still holds the session reports `audio_interrupted(true)` just
    /// before the join; that report must hold.
    fn interruption_ends_with_the_show(&mut self) {
        self.interrupted = false;
    }

    /// Closes a session off the task; its pipe comes back as `PipeBack`.
    fn close(&self, s: Box<Session>) {
        let up = self.up.clone();
        tokio::spawn(async move {
            let _ = up.send(match close_blocking(s).await {
                Some(p) => Up::PipeBack(p),
                None => Up::PipeLost,
            });
        });
    }

    fn stop(&mut self, reason: StopReason) {
        self.debounce = None;
        self.interruption_ends_with_the_show();
        self.set_tx(false);
        self.probe_release();
        if let Phase::Live { session, .. } = std::mem::replace(&mut self.phase, Phase::Stopped) {
            self.close(session);
        }
        self.panel = None;
        self.emit(ClientState::Stopped { reason });
    }

    /// The live session is gone or the network changed: drop the keys and join again.
    fn rejoin(&mut self) {
        let Phase::Live { session, .. } = std::mem::replace(&mut self.phase, Phase::Idle) else {
            return;
        };
        self.debounce = None;
        session.set_tx(false);
        self.view.tx.store(false, Ordering::Release);
        if let Some(p) = self.panel.take() {
            self.panel = Some(reduce(&p, &PanelEvent::ConnectionLost));
            self.dirty = true;
        }
        self.ring_on = false;
        self.start(Hand::Session(session), true);
    }

    fn start(&mut self, hand: Hand, reconnect: bool) {
        let Some(target) = self.target.clone() else {
            if let Hand::Pipe(p) = hand {
                self.pipe = Some(p);
            }
            return;
        };
        self.id += 1;
        let id = self.id;
        let cancel = Arc::new(Cancel::default());
        self.phase = Phase::Attempting {
            id,
            cancel: cancel.clone(),
        };
        self.emit(if reconnect {
            ClientState::Reconnecting { attempt: 1 }
        } else {
            ClientState::Placing
        });
        let a = Attempt {
            id,
            target,
            origin: self.origin.clone(),
            reconnect,
            opts: self.opts.clone(),
            jitter: self.jitter.clone(),
            view: self.view.clone(),
            up: self.up.clone(),
            cancel,
            media_retried: false,
        };
        tokio::spawn(a.run(hand));
    }

    fn up(&mut self, u: Up) {
        match u {
            Up::State(id, s) => {
                if self.attempting(id) {
                    self.emit(s);
                }
            }
            Up::Rejoin(id, code, rejoin) => {
                if let Some(Target::Guest {
                    code: c, rejoin: r, ..
                }) = &mut self.target
                    && *c == code
                {
                    *r = Some(rejoin.clone());
                }
                if self.attempting(id) {
                    self.listener.on_rejoin(code, rejoin);
                }
            }
            Up::Done(id, outcome) => self.done(id, outcome),
            Up::Event(id, ev) => {
                if !matches!(self.phase, Phase::Live { id: g, .. } if g == id) {
                    return;
                }
                match ev {
                    SessionEvent::Msg(m) => {
                        let at = self.now_ms();
                        self.apply(PanelEvent::Server { msg: m, at });
                    }
                    SessionEvent::Closed(_) => self.rejoin(),
                }
            }
            Up::PipeBack(p) => self.pipe_home(p),
            Up::PipeLost => self.broken(),
        }
    }

    fn attempting(&self, id: u64) -> bool {
        matches!(self.phase, Phase::Attempting { id: g, .. } if g == id)
    }

    fn pipe_home(&mut self, p: AudioPipe) {
        self.pipe = Some(p);
        if let Some(t) = self.pending.take() {
            self.join(t);
        }
    }

    /// The pipe is lost (a panic in the session code): every later join stops at once with
    /// `ServerError` instead of running a session wired to no device.
    fn broken(&mut self) {
        self.broken = true;
        if matches!(self.phase, Phase::Attempting { .. }) {
            self.phase = Phase::Stopped;
            self.stop(StopReason::ServerError);
        }
        // A join parked while the pipe was coming back is answered, not dropped.
        if self.pending.take().is_some() {
            self.state = None;
            self.emit(ClientState::Stopped {
                reason: StopReason::ServerError,
            });
        }
    }

    fn done(&mut self, id: u64, outcome: Outcome) {
        if let Outcome::Broken = outcome {
            return self.broken();
        }
        if !self.attempting(id) {
            // Left (or replaced) while it ran.
            match outcome {
                Outcome::Live(s, _) => self.close(s),
                Outcome::Stopped(_, p) | Outcome::Cancelled(p) => self.pipe_home(p),
                Outcome::Broken => unreachable!("handled above"),
            }
            return;
        }
        match outcome {
            Outcome::Live(session, events) => self.live(id, session, events),
            Outcome::Stopped(reason, p) => {
                self.phase = Phase::Stopped;
                self.stop(reason);
                self.pipe_home(p);
            }
            Outcome::Cancelled(p) => {
                self.phase = Phase::Stopped;
                self.pipe_home(p);
            }
            Outcome::Broken => unreachable!("handled above"),
        }
    }

    fn live(&mut self, id: u64, session: Box<Session>, events: Receiver<SessionEvent>) {
        let up = self.up.clone();
        // The session's events arrive on a std channel; a blocking-pool thread forwards them until
        // the session's senders are gone.
        tokio::task::spawn_blocking(move || {
            while let Ok(ev) = events.recv() {
                if up.send(Up::Event(id, ev)).is_err() {
                    break;
                }
            }
        });
        let next = restored(session.welcome(), self.mic(), self.panel.as_ref());
        session.set_tx(false);
        session.set_ear(self.ear);
        session.set_sidetone_db(self.sidetone);
        // The route may have left the headset after this join read its jitter floor.
        if self.route != Route::Headset {
            session.raise_jitter_floor(JitterConfig::DEFAULT.min_ms);
        }
        for m in restore_msgs(&next) {
            session.send(m);
        }
        let path = session.media_path().unwrap_or(MediaPath::Direct);
        self.view.tx.store(false, Ordering::Release);
        self.panel = Some(next);
        self.dirty = true;
        self.ring_on = false;
        self.phase = Phase::Live { id, session };
        // Probe mode survives a reconnect: its key latches again on the new session.
        if let Some(p) = &mut self.probing {
            p.latch_pending = p.channel.is_some();
        }
        self.emit(ClientState::Live { path });
    }

    /// One panel event: reduce, tell the node what changed, set the talk gate.
    fn apply(&mut self, e: PanelEvent) {
        let Some(prev) = self.panel.take() else {
            return;
        };
        let next = reduce(&prev, &e);
        if let Some(s) = self.session() {
            // The gate first: a released key stops the audio before the node hears the release.
            let tx = tx_enabled(&next);
            s.set_tx(tx);
            self.view.tx.store(tx, Ordering::Release);
            for m in outbound(&prev, &next) {
                s.send(m);
            }
            if matches!(e, PanelEvent::Server { .. })
                && next
                    .signals
                    .iter()
                    .any(|(ch, sig)| prev.signals.get(ch) != Some(sig))
            {
                s.signal();
            }
        }
        let reload = next.reload;
        self.panel = Some(next);
        self.dirty = true;
        self.update_ring();
        if reload {
            self.stop(StopReason::UpdateRequired);
        }
    }

    fn update_ring(&mut self) {
        let now = self.now_ms();
        let want = self
            .panel
            .as_ref()
            .is_some_and(|p| ringing_from(p, now).is_some());
        if want != self.ring_on
            && let Some(s) = self.session()
        {
            s.ring(want);
            self.ring_on = want;
        }
    }

    fn tick(&mut self) {
        self.ticks = self.ticks.wrapping_add(1);
        let floor = self.session().map_or(0, Session::jitter_floor_ms);
        self.view.live_floor.store(floor, Ordering::Release);
        self.probe_tick();
        let Some(p) = &self.panel else {
            return;
        };
        if !self.dirty && !self.ticks.is_multiple_of(SNAPSHOT_REFRESH_TICKS) {
            return;
        }
        self.dirty = false;
        let snap = snapshot(p, self.now_ms());
        if self.shown.as_ref() != Some(&snap) {
            self.shown = Some(snap.clone());
            self.listener.on_panel(snap);
        }
        self.update_ring();
    }
}

/// The panel after a `Welcome`: fresh, keeping the listens (on, level) and feed listens `held` had
/// for channels and feeds still assigned. Never a key.
fn restored(w: &Welcome, mic: Mic, held: Option<&PanelState>) -> PanelState {
    let mut p = PanelState::initial(w, mic);
    if let Some(h) = held {
        for (ch, l) in p.listen.iter_mut() {
            if let Some(old) = h.listen.get(ch) {
                *l = *old;
            }
        }
        for (f, l) in p.feed_listen.iter_mut() {
            if let Some(old) = h.feed_listen.get(f) {
                *l = *old;
            }
        }
    }
    p
}

/// What the node is told after `Welcome` so it matches a restored panel: every listen and feed
/// listen it holds (the node starts each at the assign's values).
fn restore_msgs(p: &PanelState) -> Vec<ClientMsg> {
    let mut out = Vec::new();
    for (&channel, l) in &p.listen {
        out.push(ClientMsg::Listen {
            channel,
            on: l.on,
            level_db: crate::panel::clamp_level(l.level_db, 0.0) as f32,
        });
    }
    for (&feed, l) in &p.feed_listen {
        out.push(if l.set {
            ClientMsg::FeedListen {
                feed,
                on: l.on,
                level_db: Some(crate::panel::clamp_level(l.level_db, 0.0) as f32),
                pan: Some(crate::panel::clamp_pan(l.pan, 0.0) as f32),
            }
        } else {
            ClientMsg::FeedListen {
                feed,
                on: l.on,
                level_db: None,
                pan: None,
            }
        });
    }
    out
}

/// Stands in for a pipe lost to a panic in `Session::join` or `close`: its device ends are gone, so
/// it is only ever dropped (the client is marked broken and never joins on it).
fn placeholder_pipe() -> AudioPipe {
    AudioPipe::new(JitterConfig::DEFAULT).0
}

/// How a try failed.
enum Fail {
    /// Stop with this reason.
    Final(StopReason),
    /// Try again after the backoff.
    Transient,
    Cancelled,
    /// The pipe was lost to a panic: the client cannot join again.
    Broken,
}

/// Placing and joining, retried with backoff until live, final, given up or cancelled. Runs as
/// its own task; reports to the client task only through `up`.
struct Attempt {
    id: u64,
    target: Target,
    origin: Result<Url, PlaceError>,
    reconnect: bool,
    opts: ClientOptions,
    jitter: Arc<Mutex<JitterConfig>>,
    view: Arc<TestView>,
    up: UnboundedSender<Up>,
    cancel: Arc<Cancel>,
    /// A media timeout was already retried in this attempt.
    media_retried: bool,
}

impl Attempt {
    fn state(&self, s: ClientState) {
        let _ = self.up.send(Up::State(self.id, s));
    }

    fn done(&self, o: Outcome) {
        let _ = self.up.send(Up::Done(self.id, o));
    }

    async fn run(mut self, hand: Hand) {
        let mut pipe = match hand {
            Hand::Pipe(p) => p,
            Hand::Session(s) => match close_blocking(s).await {
                Some(p) => p,
                // The close panicked: the pipe is lost and the client cannot continue.
                None => return self.done(Outcome::Broken),
            },
        };
        let worker = match &self.origin {
            Ok(o) => Worker::new(o),
            Err(e) => Err(e.clone()),
        };
        let worker = match worker {
            Ok(w) => w,
            Err(e) => return self.done(Outcome::Stopped(StopReason::from(&e), pipe)),
        };
        let began = Instant::now();
        let mut tries = 0u32;
        loop {
            if self.cancel.is() {
                return self.done(Outcome::Cancelled(pipe));
            }
            tries += 1;
            // A first join that is retried was never live: it shows placing again, not reconnecting.
            self.state(if self.reconnect {
                ClientState::Reconnecting { attempt: tries }
            } else {
                ClientState::Placing
            });
            let give_up = self.opts.give_up;
            let left = give_up.saturating_sub(began.elapsed());
            match self.try_once(&worker, pipe, tries, left).await {
                Ok((s, rx)) => return self.done(Outcome::Live(s, rx)),
                Err((Fail::Final(r), p)) => return self.done(Outcome::Stopped(r, p)),
                Err((Fail::Cancelled, p)) => return self.done(Outcome::Cancelled(p)),
                // `p` is a placeholder with no device end: never used.
                Err((Fail::Broken, _)) => return self.done(Outcome::Broken),
                Err((Fail::Transient, p)) => pipe = p,
            }
            let i = (tries as usize - 1).min(BACKOFF_MS.len() - 1);
            let wait = Duration::from_millis(BACKOFF_MS[i]);
            // Checked between tries: a join in flight (at most one connect window) finishes first.
            if began.elapsed() + wait >= give_up {
                return self.done(Outcome::Stopped(StopReason::GaveUp, pipe));
            }
            if self.cancel.race(tokio::time::sleep(wait)).await.is_none() {
                return self.done(Outcome::Cancelled(pipe));
            }
        }
    }

    /// One try: place (a `Draining` node is replaced once) and join. The error hands the pipe
    /// back by value, as `Session::join` does.
    #[allow(clippy::type_complexity, clippy::result_large_err)]
    async fn try_once(
        &mut self,
        worker: &Worker,
        mut pipe: AudioPipe,
        tries: u32,
        left: Duration,
    ) -> Result<(Box<Session>, Receiver<SessionEvent>), (Fail, AudioPipe)> {
        let mut replaced = false;
        loop {
            let cancel = self.cancel.clone();
            let placed = cancel
                .race(tokio::time::timeout(left, self.place(worker, tries)))
                .await;
            let placement = match placed {
                None => return Err((Fail::Cancelled, pipe)),
                Some(Err(_)) => return Err((Fail::Final(StopReason::GaveUp), pipe)),
                Some(Ok(Err(f))) => return Err((f, pipe)),
                Some(Ok(Ok(p))) => p,
            };
            if !self.reconnect {
                self.state(ClientState::Connecting);
            }
            let jitter = *self.jitter.lock().unwrap_or_else(PoisonError::into_inner);
            *self
                .view
                .jitter
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(jitter);
            let opts = MediaOptions {
                jitter,
                connect_window: self.opts.connect_window,
                test: self
                    .view
                    .net
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .unwrap_or(self.opts.test_net),
            };
            let (tx, rx) = std::sync::mpsc::channel();
            let joined = tokio::task::spawn_blocking(move || {
                Session::join(
                    &placement.node,
                    &placement.token,
                    &placement.ice,
                    &opts,
                    pipe,
                    tx,
                )
            })
            .await;
            let joined = match joined {
                Ok(j) => j,
                Err(_) => return Err((Fail::Broken, placeholder_pipe())),
            };
            match joined {
                Ok(s) => {
                    let s = Box::new(s);
                    if self.cancel.is() {
                        return match close_blocking(s).await {
                            Some(p) => Err((Fail::Cancelled, p)),
                            None => Err((Fail::Broken, placeholder_pipe())),
                        };
                    }
                    return Ok((s, rx));
                }
                Err((JoinError::Refused(ErrorCode::Draining), p)) if !replaced => {
                    replaced = true;
                    pipe = p;
                }
                // Owner ruling 2026-12-26: on a reconnect, media that timed out after the network
                // changed during this attempt gets one more try (the old path may have vanished
                // mid-join); a second timeout, or one with no change, is final.
                Err((JoinError::MediaTimeout, p))
                    if self.reconnect
                        && !self.media_retried
                        && self.cancel.net_changed.swap(false, Ordering::AcqRel) =>
                {
                    self.media_retried = true;
                    return Err((Fail::Transient, p));
                }
                Err((e, p)) => return Err((join_fail(&e), p)),
            }
        }
    }

    /// Asks the Worker for a node (status updates go to the client).
    async fn place(&mut self, worker: &Worker, tries: u32) -> Result<crate::api::Placement, Fail> {
        let up = self.up.clone();
        let id = self.id;
        let mut on_status = move |s: PlaceStatus| {
            if let PlaceStatus::Starting { retry_after_s } = s {
                let _ = up.send(Up::State(id, ClientState::Starting { retry_after_s }));
            }
        };
        let r = match &mut self.target {
            Target::Guest { code, name, rejoin } => {
                // A fresh join (the person pressed Join) may fall back from a refused rejoin to
                // the name once; a re-placement may not (web `placeGuest`).
                let fresh = !self.reconnect && tries == 1;
                match worker
                    .place_guest(code, name, rejoin.as_deref(), fresh, &mut on_status)
                    .await
                {
                    Ok(g) => {
                        if let Some(r) = g.rejoin {
                            *rejoin = Some(r.clone());
                            let _ = self.up.send(Up::Rejoin(self.id, code.clone(), r));
                        }
                        Ok(g.placement)
                    }
                    Err(e) => Err(e),
                }
            }
            Target::SignedIn { app_session, show } => {
                worker
                    .place_signed_in(app_session, show, &mut on_status)
                    .await
            }
        };
        r.map_err(|e| place_fail(&e, self.reconnect))
    }
}

/// A placement error: no answer is retried; a server error is retried on a reconnect (Manage or
/// the Worker briefly down must never end a show) and final on the first join; the rest are final.
fn place_fail(e: &PlaceError, reconnect: bool) -> Fail {
    match e {
        PlaceError::Network(_) => Fail::Transient,
        PlaceError::ServerError if reconnect => Fail::Transient,
        e => Fail::Final(StopReason::from(e)),
    }
}

/// A join error: media that cannot connect is final (`MediaBlocked`), as are the node's refusals
/// that a new placement cannot change; the rest are retried.
fn join_fail(e: &JoinError) -> Fail {
    match e {
        JoinError::MediaTimeout => Fail::Final(StopReason::MediaBlocked),
        JoinError::Refused(code) => match code {
            ErrorCode::BadVersion => Fail::Final(StopReason::UpdateRequired),
            ErrorCode::NotAMember | ErrorCode::NotPermitted => Fail::Final(StopReason::NotOnShow),
            ErrorCode::ShowFull => Fail::Final(StopReason::AtCapacity),
            ErrorCode::Draining
            | ErrorCode::BadToken
            | ErrorCode::Internal
            | ErrorCode::Busy
            | ErrorCode::RateLimited => Fail::Transient,
        },
        JoinError::Network(_) => Fail::Transient,
    }
}
