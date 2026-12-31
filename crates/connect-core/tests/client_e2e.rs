//! `ConnectClient` end to end (plan Task 6): an in-process node (`connect_server::run_for_test`),
//! a mock Connect Worker (wiremock) answering placements with fresh test tokens, and a recording
//! WebSocket proxy between the core and the node (it logs every client message per connection,
//! drops connections on demand and can refuse the next `Hello` with an error code). The client's
//! `AudioPort` is driven through the C ABI by a software device thread (5 ms cycles).
//!
//! Show: channels 1 and 2. `mb_c1` (the core) talks and listens on 1 and listens on 2; `mb_tl`
//! (test client) listens on 1.

#[path = "../../connect-server/tests/common/mod.rs"]
mod common;

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use connect_core::audio::ffi::{CcAudio, cc_audio_capture, cc_audio_render};
use connect_core::audio::{JitterConfig, host_ns};
use connect_core::client::{
    AudioPort, ClientListener, ClientOptions, ClientState, ConnectClient, NetworkKind, Route,
    StopReason,
};
use connect_core::panel::{KeyState, PanelInput, PanelSnapshot};
use connect_core::session::{MediaPath, TestNet};
use connect_proto::{
    Channel, ClientMsg, ErrorCode, KeyAction, MemberConfig, ServerMsg, ShowConfig,
};
use connect_server::{StaticShowSource, TestNode};
use connect_testclient::TestClient;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const C1: &str = "mb_c1";
const TL: &str = "mb_tl";
const CODE: &str = "k3ycode";
const REJOIN: &str = "rj-1";

/// One test at a time: each runs a node, real-time threads and a device.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn member(id: &str, assigns: Vec<connect_proto::Assign>) -> MemberConfig {
    common::member(id, id, assigns)
}

fn show() -> ShowConfig {
    let a = common::assign;
    ShowConfig {
        show: common::SHOW.into(),
        org: common::ORG.into(),
        name: "Client".into(),
        version: 1,
        channels: (1..=2)
            .map(|id| Channel {
                id,
                name: format!("Ch {id}"),
                color: "#336699".into(),
            })
            .collect(),
        members: vec![
            member(C1, vec![a(1, true, true), a(2, false, true)]),
            member(TL, vec![a(1, false, true)]),
        ],
        feeds: vec![],
        ifbs: vec![],
        ifb_duck_db: connect_proto::DEFAULT_DUCK_DB,
        slug: None,
    }
}

async fn node() -> TestNode {
    let shows = Arc::new(StaticShowSource::new(vec![show()]));
    connect_server::run_for_test(shows, common::verifier()).await
}

// ---------------------------------------------------------------------------------------------
// Recording WebSocket proxy.

#[derive(Default)]
struct ProxyState {
    /// (connection index, message) for every client message, in order.
    log: Mutex<Vec<(usize, ClientMsg)>>,
    conns: Mutex<Vec<CancellationToken>>,
    refuse: Mutex<Option<ErrorCode>>,
    count: AtomicUsize,
}

struct Proxy {
    addr: SocketAddr,
    st: Arc<ProxyState>,
}

impl Proxy {
    async fn start(node: SocketAddr) -> Proxy {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let st = Arc::new(ProxyState::default());
        let s2 = st.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = l.accept().await {
                let st = s2.clone();
                tokio::spawn(async move {
                    let idx = st.count.fetch_add(1, Ordering::SeqCst);
                    let Ok(mut down) = tokio_tungstenite::accept_async(tcp).await else {
                        return;
                    };
                    let refuse = st.refuse.lock().unwrap().take();
                    if let Some(code) = refuse {
                        if let Some(Ok(Message::Text(t))) = down.next().await
                            && let Ok(m) = serde_json::from_str::<ClientMsg>(&t)
                        {
                            st.log.lock().unwrap().push((idx, m));
                        }
                        let e = ServerMsg::Error {
                            code,
                            message: "test".into(),
                        };
                        let _ = down
                            .send(Message::Text(serde_json::to_string(&e).unwrap().into()))
                            .await;
                        let _ = down.close(None).await;
                        return;
                    }
                    let Ok((up, _)) =
                        tokio_tungstenite::connect_async(format!("ws://{node}/ws")).await
                    else {
                        return;
                    };
                    let cancel = CancellationToken::new();
                    st.conns.lock().unwrap().push(cancel.clone());
                    let (mut dtx, mut drx) = down.split();
                    let (mut utx, mut urx) = up.split();
                    let log = st.clone();
                    let c2s = async move {
                        while let Some(Ok(m)) = drx.next().await {
                            if let Message::Text(t) = &m
                                && let Ok(cm) = serde_json::from_str::<ClientMsg>(t)
                            {
                                log.log.lock().unwrap().push((idx, cm));
                            }
                            if utx.send(m).await.is_err() {
                                break;
                            }
                        }
                    };
                    let s2c = async move {
                        while let Some(Ok(m)) = urx.next().await {
                            if dtx.send(m).await.is_err() {
                                break;
                            }
                        }
                    };
                    // Either side ending, or a drop, ends both: the sockets go without a close.
                    tokio::select! {
                        _ = c2s => {}
                        _ = s2c => {}
                        _ = cancel.cancelled() => {}
                    }
                });
            }
        });
        Proxy { addr, st }
    }

    /// What the Worker answers for this node (its origin; the core appends `/ws`).
    fn node_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Drops every proxied connection (the core sees its control socket fail).
    fn drop_all(&self) {
        for c in self.st.conns.lock().unwrap().drain(..) {
            c.cancel();
        }
    }

    fn refuse_next(&self, code: ErrorCode) {
        *self.st.refuse.lock().unwrap() = Some(code);
    }

    fn log(&self) -> Vec<(usize, ClientMsg)> {
        self.st.log.lock().unwrap().clone()
    }

    fn conn_log(&self, idx: usize) -> Vec<ClientMsg> {
        self.log()
            .into_iter()
            .filter(|(i, _)| *i == idx)
            .map(|(_, m)| m)
            .collect()
    }

    fn connections(&self) -> usize {
        self.st.count.load(Ordering::SeqCst)
    }
}

// ---------------------------------------------------------------------------------------------
// Mock Worker.

struct Worker {
    server: MockServer,
    signed_out: Arc<AtomicBool>,
    /// `/api/join` answers 500 (a Worker or Manage outage).
    failing: Arc<AtomicBool>,
    /// When each `/api/join` request arrived.
    join_times: Arc<Mutex<Vec<Instant>>>,
}

impl Worker {
    async fn start(node_url: String) -> Worker {
        let server = MockServer::start().await;
        let signed_out = Arc::new(AtomicBool::new(false));
        let failing = Arc::new(AtomicBool::new(false));
        let join_times = Arc::new(Mutex::new(Vec::new()));
        let n = node_url.clone();
        Mock::given(method("POST"))
            .and(path("/api/guest"))
            .respond_with(move |r: &Request| {
                let b: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
                if b.get("name") == Some(&json!("")) {
                    return ResponseTemplate::new(400).set_body_json(json!({"error": "name"}));
                }
                let mut out = json!({"node": n, "token": common::token(C1), "ice": []});
                if b.get("name").is_some() {
                    out["rejoin"] = json!(REJOIN);
                }
                ResponseTemplate::new(200).set_body_json(out)
            })
            .mount(&server)
            .await;
        let so = signed_out.clone();
        let (fail, times) = (failing.clone(), join_times.clone());
        Mock::given(method("POST"))
            .and(path("/api/join"))
            .respond_with(move |r: &Request| {
                times.lock().unwrap().push(Instant::now());
                if fail.load(Ordering::SeqCst) {
                    return ResponseTemplate::new(500);
                }
                let auth = r
                    .headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if so.load(Ordering::SeqCst) || auth != "ConnectApp app-sess" {
                    return ResponseTemplate::new(401)
                        .set_body_json(json!({"error": "signed_out"}));
                }
                ResponseTemplate::new(200)
                    .set_body_json(json!({"node": node_url, "token": common::token(C1), "ice": []}))
            })
            .mount(&server)
            .await;
        Worker {
            server,
            signed_out,
            failing,
            join_times,
        }
    }

    async fn requests(&self, p: &str) -> Vec<Value> {
        self.server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|r| r.url.path() == p)
            .map(|r| serde_json::from_slice(&r.body).unwrap_or(Value::Null))
            .collect()
    }

    async fn placements(&self) -> usize {
        self.requests("/api/guest").await.len() + self.requests("/api/join").await.len()
    }
}

// ---------------------------------------------------------------------------------------------
// Listener and device.

#[derive(Default)]
struct Rec {
    states: Mutex<Vec<ClientState>>,
    panels: Mutex<Vec<PanelSnapshot>>,
    /// For each panel, how many states the listener had seen when it arrived (both callbacks run
    /// on the one `cc-client` thread, so this orders panels against states exactly).
    panel_after: Mutex<Vec<usize>>,
    rejoins: Mutex<Vec<(String, String)>>,
    /// The thread every callback ran on.
    threads: Mutex<Vec<String>>,
}

impl Rec {
    fn note_thread(&self) {
        let t = std::thread::current();
        self.threads
            .lock()
            .unwrap()
            .push(t.name().unwrap_or("<unnamed>").to_owned());
    }
}

impl ClientListener for Rec {
    fn on_state(&self, state: ClientState) {
        self.note_thread();
        self.states.lock().unwrap().push(state);
    }
    fn on_panel(&self, panel: PanelSnapshot) {
        self.note_thread();
        let states = self.states.lock().unwrap().len();
        self.panel_after.lock().unwrap().push(states);
        self.panels.lock().unwrap().push(panel);
    }
    fn on_rejoin(&self, code: String, rejoin: String) {
        self.note_thread();
        self.rejoins.lock().unwrap().push((code, rejoin));
    }
}

/// A software device on the port's C ABI: 240-frame cycles (5 ms), a 440 Hz tone at -20 dBFS.
struct Device {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Device {
    fn start(port: Arc<AudioPort>) -> Device {
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let thread = std::thread::Builder::new()
            .name("test-dev".into())
            .spawn(move || {
                connect_rt::hires_process();
                let a = port.raw() as usize as *mut CcAudio;
                let mut mic = [0f32; 240];
                let mut out = [0f32; 480];
                let mut phase = 0f32;
                let mut next = Instant::now();
                while !s.load(Ordering::Relaxed) {
                    for x in &mut mic {
                        *x = 0.1 * phase.sin();
                        phase = (phase + 2.0 * std::f32::consts::PI * 440.0 / 48_000.0)
                            % (2.0 * std::f32::consts::PI);
                    }
                    let t = host_ns(next);
                    // SAFETY: the port lives as long as `port` (held by this thread); this thread
                    // is the only capture and render caller.
                    unsafe {
                        cc_audio_capture(a, mic.as_ptr(), 240, t);
                        cc_audio_render(a, out.as_mut_ptr(), 240, t);
                    }
                    next += Duration::from_millis(5);
                    connect_rt::sleep_until(next, 500);
                }
            })
            .unwrap();
        Device {
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Harness.

struct H {
    node: TestNode,
    proxy: Proxy,
    worker: Worker,
    rec: Arc<Rec>,
    client: Arc<ConnectClient>,
    _dev: Device,
}

impl H {
    async fn new() -> H {
        Self::with(ClientOptions::default(), None).await
    }

    async fn with(opts: ClientOptions, refuse: Option<ErrorCode>) -> H {
        let node = node().await;
        let proxy = Proxy::start(node.ws).await;
        if let Some(c) = refuse {
            proxy.refuse_next(c);
        }
        let worker = Worker::start(proxy.node_url()).await;
        let rec = Arc::new(Rec::default());
        let client = ConnectClient::with_options(worker.server.uri(), rec.clone(), opts);
        let dev = Device::start(client.audio_port());
        H {
            node,
            proxy,
            worker,
            rec,
            client,
            _dev: dev,
        }
    }

    fn join(&self) {
        self.client.join_guest(CODE.into(), "Core".into(), None);
    }

    fn states(&self) -> Vec<ClientState> {
        self.rec.states.lock().unwrap().clone()
    }

    fn last_panel(&self) -> Option<PanelSnapshot> {
        self.rec.panels.lock().unwrap().last().cloned()
    }

    /// Waits until a state from index `from` on matches; its index.
    async fn wait_state(
        &self,
        from: usize,
        t: Duration,
        what: &str,
        pred: impl Fn(&ClientState) -> bool,
    ) -> usize {
        let deadline = Instant::now() + t;
        loop {
            let s = self.states();
            if let Some(i) = s.iter().skip(from).position(&pred) {
                return from + i;
            }
            assert!(
                Instant::now() < deadline,
                "no {what} within {t:?}; states {s:?}"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn live(&self, from: usize, t: Duration) -> usize {
        self.wait_state(from, t, "Live", |s| matches!(s, ClientState::Live { .. }))
            .await
    }

    async fn reconnecting(&self, from: usize, t: Duration) -> usize {
        self.wait_state(from, t, "Reconnecting", |s| {
            matches!(s, ClientState::Reconnecting { .. })
        })
        .await
    }

    async fn stopped(&self, t: Duration) -> StopReason {
        let i = self
            .wait_state(0, t, "Stopped", |s| {
                matches!(s, ClientState::Stopped { .. })
            })
            .await;
        match self.states()[i] {
            ClientState::Stopped { reason } => reason,
            _ => unreachable!(),
        }
    }

    /// The first snapshot the listener got after state `i` (snapshots are coalesced every 33 ms,
    /// so the last one seen when that state arrives can still be from before it).
    async fn first_panel_after_state(&self, i: usize, t: Duration) -> PanelSnapshot {
        let deadline = Instant::now() + t;
        loop {
            let after = self.rec.panel_after.lock().unwrap().clone();
            if let Some(k) = after.iter().position(|&n| n > i) {
                return self.rec.panels.lock().unwrap()[k].clone();
            }
            assert!(
                Instant::now() < deadline,
                "no panel after state {i} within {t:?}; states {:?}",
                self.states()
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// Waits until the last snapshot matches.
    async fn panel_until(&self, t: Duration, what: &str, pred: impl Fn(&PanelSnapshot) -> bool) {
        let deadline = Instant::now() + t;
        loop {
            if self.last_panel().as_ref().is_some_and(&pred) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "no panel with {what} within {t:?}; last {:?}",
                self.last_panel()
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// Waits until the proxy logged a client message on any connection from `conn` on.
    async fn sent(&self, conn: usize, t: Duration, what: &str, pred: impl Fn(&ClientMsg) -> bool) {
        let deadline = Instant::now() + t;
        loop {
            if self.proxy.log().iter().any(|(i, m)| *i >= conn && pred(m)) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "node never got {what}; log {:?}",
                self.proxy.log()
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    fn audio_packets(&self) -> u64 {
        self.node.stats.audio_packets.load(Ordering::Relaxed)
    }

    async fn leave(&self) {
        self.client.leave();
        let _ = self.stopped(Duration::from_secs(5)).await;
        // The session closes off the client task: give it its 500 ms.
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
}

fn key_msg(m: &ClientMsg, ch: u16, a: KeyAction) -> bool {
    matches!(m, ClientMsg::Key { channel, action } if *channel == ch && *action == a)
}

fn strip_key(p: &PanelSnapshot, ch: u16) -> KeyState {
    p.strips
        .iter()
        .find(|s| s.channel == ch)
        .map(|s| s.talk)
        .unwrap_or(KeyState::Off)
}

const LIVE_IN: Duration = Duration::from_secs(10);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn join_reaches_live_and_publishes_snapshots() {
    let _g = SERIAL.lock().await;
    let h = H::new().await;
    h.join();
    h.live(0, LIVE_IN).await;
    assert_eq!(
        h.states(),
        vec![
            ClientState::Placing,
            ClientState::Connecting,
            ClientState::Live {
                path: MediaPath::Direct
            }
        ]
    );
    h.panel_until(Duration::from_secs(1), "strips", |_| true)
        .await;
    let first = h.rec.panels.lock().unwrap()[0].clone();
    assert_eq!(first.strips.len(), 2);
    assert_eq!(first.strips[0].channel, 1);
    assert!(first.strips[0].can_talk);
    assert!(!first.strips[1].talk_allowed);
    assert!(first.strips[1].listening);
    assert!(!first.tx);
    h.leave().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn talk_key_gates_uplink() {
    let _g = SERIAL.lock().await;
    let h = H::new().await;
    h.join();
    h.live(0, LIVE_IN).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let idle = h.audio_packets();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(h.audio_packets(), idle, "audio before any key");

    h.client.input(PanelInput::Press { channel: 1 });
    let deadline = Instant::now() + Duration::from_secs(2);
    while h.audio_packets() < idle + 30 {
        assert!(Instant::now() < deadline, "node heard no audio after press");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(h.client.test_tx());
    h.sent(0, Duration::from_secs(1), "Key Down", |m| {
        key_msg(m, 1, KeyAction::Down)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    // Held past the tap time: a release, not a latch.
    h.client.input(PanelInput::Release { channel: 1 });
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(!h.client.test_tx());
    let after = h.audio_packets();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(h.audio_packets(), after, "audio after release");
    h.sent(0, Duration::from_secs(1), "Key Up", |m| {
        key_msg(m, 1, KeyAction::Up)
    })
    .await;
    h.leave().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn network_change_rejoins_and_restores_listens() {
    let _g = SERIAL.lock().await;
    let h = H::new().await;
    h.join();
    let i = h.live(0, LIVE_IN).await;
    h.client.input(PanelInput::Level {
        channel: 2,
        level_db: -12.0,
    });
    h.client.input(PanelInput::Latch { channel: 1 });
    h.sent(0, Duration::from_secs(1), "Key Latch", |m| {
        key_msg(m, 1, KeyAction::Latch)
    })
    .await;
    assert!(h.client.test_tx());

    let t0 = Instant::now();
    h.client.network_changed();
    let r = h.reconnecting(i + 1, Duration::from_secs(3)).await;
    let l = h.live(r + 1, Duration::from_secs(3)).await;
    assert!(
        t0.elapsed() < Duration::from_secs(3),
        "live again after {:?}",
        t0.elapsed()
    );
    assert_eq!(l, r + 1, "states {:?}", h.states());

    // Nothing latched after; the listen level held. The new session's first panel: a reconnect
    // faster than the 33 ms snapshot tick publishes no `Lost` panel in between, so the last panel
    // seen when `Live` arrives can still be the old session's (link up, latched).
    assert!(!h.client.test_tx());
    let p = h.first_panel_after_state(l, Duration::from_secs(1)).await;
    assert_eq!(p.link, connect_core::panel::LinkState::Up);
    assert_eq!(strip_key(&p, 1), KeyState::Off);
    assert_eq!(p.strips[1].level_db, -12.0);
    assert!(p.strips[1].listening);

    // The node got the listen again after the new Welcome, and no key.
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        let log = h.proxy.conn_log(1);
        if log.iter().any(|m| {
            matches!(m, ClientMsg::Listen { channel: 2, on: true, level_db } if *level_db == -12.0)
        }) {
            assert!(matches!(log[0], ClientMsg::Hello { .. }), "{log:?}");
            assert!(!log.iter().any(|m| matches!(m, ClientMsg::Key { .. })), "{log:?}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no Listen after the rejoin: {log:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(h.worker.placements().await, 2);
    h.leave().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn network_change_burst_rejoins_once() {
    let _g = SERIAL.lock().await;
    let h = H::new().await;
    h.join();
    let i = h.live(0, LIVE_IN).await;
    for _ in 0..5 {
        h.client.network_changed();
        tokio::time::sleep(Duration::from_millis(160)).await;
    }
    let r = h.reconnecting(i + 1, Duration::from_secs(3)).await;
    for _ in 0..3 {
        h.client.network_changed();
    }
    h.live(r + 1, Duration::from_secs(5)).await;
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(h.worker.placements().await, 2, "states {:?}", h.states());
    let reconnects = h
        .states()
        .iter()
        .filter(|s| matches!(s, ClientState::Reconnecting { .. }))
        .count();
    assert_eq!(reconnects, 1, "states {:?}", h.states());
    assert!(matches!(h.states().last(), Some(ClientState::Live { .. })));
    h.leave().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn set_network_switches_jitter_floor() {
    let _g = SERIAL.lock().await;
    let h = H::new().await;
    h.join();
    let mut i = h.live(0, LIVE_IN).await;
    assert_eq!(h.client.test_jitter(), Some(JitterConfig::DEFAULT));

    async fn rejoined(h: &H, i: usize) -> usize {
        let r = h.reconnecting(i + 1, Duration::from_secs(3)).await;
        h.live(r + 1, Duration::from_secs(5)).await
    }

    h.client.route_changed(Route::Headset, false);
    h.client.set_network(NetworkKind::Wired);
    i = rejoined(&h, i).await;
    assert_eq!(h.client.test_jitter(), Some(JitterConfig::WIRED));

    h.client.set_network(NetworkKind::WiFi);
    i = rejoined(&h, i).await;
    assert_eq!(h.client.test_jitter(), Some(JitterConfig::DEFAULT));

    h.client.set_network(NetworkKind::Wired);
    i = rejoined(&h, i).await;
    assert_eq!(h.client.test_jitter(), Some(JitterConfig::WIRED));

    h.client.route_changed(Route::Bluetooth, false);
    h.client.network_changed();
    rejoined(&h, i).await;
    assert_eq!(h.client.test_jitter(), Some(JitterConfig::DEFAULT));
    h.leave().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn draining_replaces_once() {
    let _g = SERIAL.lock().await;
    let h = H::with(ClientOptions::default(), Some(ErrorCode::Draining)).await;
    h.join();
    h.live(0, LIVE_IN).await;
    assert_eq!(h.worker.placements().await, 2);
    assert_eq!(h.proxy.connections(), 2);
    assert!(
        !h.states()
            .iter()
            .any(|s| matches!(s, ClientState::Reconnecting { .. })),
        "{:?}",
        h.states()
    );
    h.leave().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn signed_out_stops_reconnect() {
    let _g = SERIAL.lock().await;
    let h = H::new().await;
    h.client
        .join_signed_in("app-sess".into(), common::SHOW.into());
    h.live(0, LIVE_IN).await;
    let reqs = h.worker.requests("/api/join").await;
    assert_eq!(reqs, vec![json!({"show": common::SHOW})]);

    h.worker.signed_out.store(true, Ordering::SeqCst);
    h.proxy.drop_all();
    assert_eq!(
        h.stopped(Duration::from_secs(5)).await,
        StopReason::SignedOut
    );
    assert_eq!(h.worker.placements().await, 2);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(h.worker.placements().await, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bad_version_is_update_required() {
    let _g = SERIAL.lock().await;
    let h = H::with(ClientOptions::default(), Some(ErrorCode::BadVersion)).await;
    h.join();
    assert_eq!(
        h.stopped(Duration::from_secs(5)).await,
        StopReason::UpdateRequired
    );
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(h.worker.placements().await, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn on_rejoin_fires_with_the_guest_credential() {
    let _g = SERIAL.lock().await;
    let h = H::new().await;
    h.join();
    let i = h.live(0, LIVE_IN).await;
    assert_eq!(
        *h.rec.rejoins.lock().unwrap(),
        vec![(CODE.to_owned(), REJOIN.to_owned())]
    );
    // A reconnect re-places with the credential, never the name (no use spent).
    h.proxy.drop_all();
    h.live(i + 1, LIVE_IN).await;
    let reqs = h.worker.requests("/api/guest").await;
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0], json!({"code": CODE, "name": "Core"}));
    assert_eq!(reqs[1], json!({"code": CODE, "rejoin": REJOIN}));
    assert_eq!(h.rec.rejoins.lock().unwrap().len(), 1);
    h.leave().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn leave_releases_and_closes() {
    let _g = SERIAL.lock().await;
    let h = H::new().await;
    let mut tl = TestClient::join(h.node.ws, &common::token(TL))
        .await
        .unwrap();
    h.join();
    h.live(0, LIVE_IN).await;
    tl.wait_for(
        Duration::from_secs(3),
        |m| matches!(m, ServerMsg::Roster { sessions } if sessions.len() == 2),
    )
    .await;
    h.client.input(PanelInput::Latch { channel: 1 });
    h.sent(0, Duration::from_secs(1), "Key Latch", |m| {
        key_msg(m, 1, KeyAction::Latch)
    })
    .await;

    h.client.leave();
    let t0 = Instant::now();
    assert_eq!(h.stopped(Duration::from_secs(1)).await, StopReason::Left);
    tl.wait_for(
        Duration::from_secs(1),
        |m| matches!(m, ServerMsg::Roster { sessions } if sessions.len() == 1),
    )
    .await;
    assert!(t0.elapsed() < Duration::from_secs(1), "{:?}", t0.elapsed());
    let log = h.proxy.conn_log(0);
    let unlatch = log
        .iter()
        .position(|m| key_msg(m, 1, KeyAction::Unlatch))
        .unwrap_or_else(|| panic!("no Unlatch before the close: {log:?}"));
    let latch = log
        .iter()
        .position(|m| key_msg(m, 1, KeyAction::Latch))
        .unwrap();
    assert!(unlatch > latch);
    assert!(!h.client.test_tx());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn media_blocked_is_final() {
    let _g = SERIAL.lock().await;
    let opts = ClientOptions {
        test_net: TestNet::BlockAll,
        connect_window: Duration::from_secs(2),
        ..ClientOptions::default()
    };
    let h = H::with(opts, None).await;
    h.join();
    assert_eq!(
        h.stopped(Duration::from_secs(10)).await,
        StopReason::MediaBlocked
    );
    assert_eq!(h.worker.placements().await, 1);
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(h.worker.placements().await, 1);
    assert_eq!(h.proxy.connections(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn interruption_releases_keys() {
    let _g = SERIAL.lock().await;
    let h = H::new().await;
    h.join();
    let i = h.live(0, LIVE_IN).await;
    h.client.input(PanelInput::Latch { channel: 1 });
    h.sent(0, Duration::from_secs(1), "Key Latch", |m| {
        key_msg(m, 1, KeyAction::Latch)
    })
    .await;
    assert!(h.client.test_tx());

    h.client.audio_interrupted(true);
    h.sent(0, Duration::from_secs(1), "Key Unlatch", |m| {
        key_msg(m, 1, KeyAction::Unlatch)
    })
    .await;
    assert!(!h.client.test_tx());
    // Listen-only during the interruption: a press does nothing.
    h.client.input(PanelInput::Latch { channel: 1 });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!h.client.test_tx());

    h.client.audio_interrupted(false);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.states().len(), i + 1, "{:?}", h.states());
    assert!(!h.client.test_tx());
    h.panel_until(Duration::from_secs(1), "keys released, mic back", |p| {
        strip_key(p, 1) == KeyState::Off && p.strips[0].can_talk
    })
    .await;
    let latches = h
        .proxy
        .conn_log(0)
        .iter()
        .filter(|m| key_msg(m, 1, KeyAction::Latch))
        .count();
    assert_eq!(latches, 1);
    h.leave().await;
}

/// Final review I1: an interruption reported during a show ends with that show. A member who left
/// (or whose reconnect gave up) during a phone call and joins again after it can talk.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn interruption_does_not_outlive_the_show() {
    let _g = SERIAL.lock().await;
    let h = H::new().await;
    h.join();
    h.live(0, LIVE_IN).await;
    h.client.audio_interrupted(true);
    h.panel_until(Duration::from_secs(1), "listen-only", |p| {
        !p.strips[0].can_talk
    })
    .await;
    // Leave during the call; the call ends while stopped (the app's audio is idle, so no
    // `audio_interrupted(false)` ever comes), then join again.
    h.leave().await;
    let from = h.states().len();
    h.join();
    let i = h.live(from, LIVE_IN).await;
    let p = h.first_panel_after_state(i, Duration::from_secs(1)).await;
    assert!(p.strips[0].can_talk, "listen-only after the rejoin: {p:?}");
    h.client.input(PanelInput::Press { channel: 1 });
    h.panel_until(Duration::from_secs(1), "talking", |p| {
        strip_key(p, 1) == KeyState::Held
    })
    .await;
    assert!(h.client.test_tx(), "the mic gate opens after the rejoin");
    h.leave().await;
}

/// The other side of I1: an interruption reported between shows (the app's audio start was
/// refused because a call holds the session) holds into the next join. The reset is at the end of
/// a show, never at the join, so it cannot clear a report queued just before it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn interruption_reported_before_a_join_holds() {
    let _g = SERIAL.lock().await;
    let h = H::new().await;
    h.join();
    h.live(0, LIVE_IN).await;
    h.client.audio_interrupted(true);
    h.leave().await;
    let from = h.states().len();
    // `AudioSessionCoordinator.start()` failed (call in progress), then `JoinFlow` joins.
    h.client.audio_interrupted(true);
    h.join();
    let i = h.live(from, LIVE_IN).await;
    let p = h.first_panel_after_state(i, Duration::from_secs(1)).await;
    assert!(!p.strips[0].can_talk, "can talk during the call: {p:?}");
    h.client.input(PanelInput::Press { channel: 1 });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!h.client.test_tx(), "the mic gate opened during the call");
    h.client.audio_interrupted(false);
    h.panel_until(Duration::from_secs(1), "mic back", |p| p.strips[0].can_talk)
        .await;
    h.leave().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn audio_interrupted_during_reconnecting() {
    let _g = SERIAL.lock().await;
    let h = H::new().await;
    h.join();
    let i = h.live(0, LIVE_IN).await;
    h.client.input(PanelInput::Latch { channel: 1 });
    h.sent(0, Duration::from_secs(1), "Key Latch", |m| {
        key_msg(m, 1, KeyAction::Latch)
    })
    .await;
    h.client.network_changed();
    let r = h.reconnecting(i + 1, Duration::from_secs(3)).await;
    h.client.audio_interrupted(true);
    h.live(r + 1, Duration::from_secs(5)).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!h.client.test_tx());
    let p = h.last_panel().unwrap();
    assert_eq!(strip_key(&p, 1), KeyState::Off);
    assert!(!p.strips[0].can_talk, "listen-only while interrupted");

    h.client.audio_interrupted(false);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!h.client.test_tx(), "tx stays off until the next press");
    assert!(
        !h.proxy
            .conn_log(1)
            .iter()
            .any(|m| matches!(m, ClientMsg::Key { .. }))
    );
    h.client.input(PanelInput::Press { channel: 1 });
    h.sent(1, Duration::from_secs(1), "Key Down", |m| {
        key_msg(m, 1, KeyAction::Down)
    })
    .await;
    assert!(h.client.test_tx());
    h.leave().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn route_loss_through_the_client_releases_keys() {
    let _g = SERIAL.lock().await;
    let h = H::new().await;
    h.client.route_changed(Route::Headset, false);
    h.join();
    h.live(0, LIVE_IN).await;
    h.client.input(PanelInput::Latch { channel: 1 });
    h.sent(0, Duration::from_secs(1), "Key Latch", |m| {
        key_msg(m, 1, KeyAction::Latch)
    })
    .await;
    h.panel_until(Duration::from_secs(1), "latched", |p| {
        strip_key(p, 1) == KeyState::Latched
    })
    .await;
    assert!(h.client.test_tx());

    // Headset unplugged: the route moves to the speaker and every key releases.
    h.client.route_changed(Route::Speaker, true);
    h.sent(0, Duration::from_secs(1), "Key Unlatch", |m| {
        key_msg(m, 1, KeyAction::Unlatch)
    })
    .await;
    assert!(!h.client.test_tx());
    h.panel_until(Duration::from_secs(1), "released", |p| {
        strip_key(p, 1) == KeyState::Off && !p.tx
    })
    .await;

    // The mic going away (permission revoked) releases and makes the panel listen-only.
    h.client.input(PanelInput::Latch { channel: 1 });
    h.panel_until(Duration::from_secs(1), "latched again", |p| {
        strip_key(p, 1) == KeyState::Latched
    })
    .await;
    h.client.set_mic(false);
    h.panel_until(Duration::from_secs(1), "listen-only", |p| {
        strip_key(p, 1) == KeyState::Off && !p.strips[0].can_talk
    })
    .await;
    assert!(!h.client.test_tx());
    h.client.set_mic(true);
    h.panel_until(Duration::from_secs(1), "mic back", |p| p.strips[0].can_talk)
        .await;
    h.leave().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn callbacks_never_on_realtime_threads() {
    let _g = SERIAL.lock().await;
    let h = H::new().await;
    let t0 = Instant::now();
    h.join();
    let mut i = h.live(0, LIVE_IN).await;
    let mut round = 0;
    while t0.elapsed() < Duration::from_secs(20) {
        round += 1;
        h.client.input(PanelInput::Press { channel: 1 });
        tokio::time::sleep(Duration::from_millis(400)).await;
        h.client.input(PanelInput::Release { channel: 1 });
        h.client.input(PanelInput::Level {
            channel: 2,
            level_db: -(round as f64),
        });
        h.client.input(PanelInput::Latch { channel: 1 });
        tokio::time::sleep(Duration::from_millis(300)).await;
        h.client.route_changed(Route::Speaker, true);
        tokio::time::sleep(Duration::from_millis(300)).await;
        if round % 2 == 0 {
            h.client.network_changed();
        } else {
            h.proxy.drop_all();
        }
        i = h.reconnecting(i + 1, Duration::from_secs(5)).await;
        i = h.live(i + 1, LIVE_IN).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    h.leave().await;
    let threads: BTreeSet<String> = h.rec.threads.lock().unwrap().iter().cloned().collect();
    let forbidden = [
        "cc-sock-rx",
        "cc-net",
        "cc-uplink",
        "cc-playout",
        "test-dev",
    ];
    for t in &threads {
        assert!(
            !forbidden.contains(&t.as_str()) && !t.starts_with("cc-turn"),
            "a callback ran on {t}"
        );
    }
    assert_eq!(
        threads,
        BTreeSet::from(["cc-client".to_owned()]),
        "callbacks on {threads:?}"
    );
    assert!(h.rec.panels.lock().unwrap().len() > 10);
    assert!(round >= 3, "only {round} rounds");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn name_refused_stops_and_a_new_name_joins() {
    let _g = SERIAL.lock().await;
    let h = H::new().await;
    h.client.join_guest(CODE.into(), String::new(), None);
    assert_eq!(
        h.stopped(Duration::from_secs(5)).await,
        StopReason::NameRefused
    );
    assert_eq!(h.worker.placements().await, 1);
    // Not the end for a guest: another name joins.
    let i = h.states().len();
    h.join();
    h.live(i, LIVE_IN).await;
    assert_eq!(h.worker.placements().await, 2);
    h.leave().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn headset_loss_raises_the_live_jitter_floor() {
    let _g = SERIAL.lock().await;
    let h = H::new().await;
    h.client.route_changed(Route::Headset, false);
    h.client.set_network(NetworkKind::Wired);
    h.join();
    let i = h.live(0, LIVE_IN).await;
    assert_eq!(h.client.test_jitter(), Some(JitterConfig::WIRED));
    let client = h.client.clone();
    let floor = |want: u32| {
        let client = client.clone();
        async move {
            let deadline = Instant::now() + Duration::from_secs(1);
            loop {
                if client.test_live_jitter_floor_ms() == Some(want) {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "floor {:?}, want {want}",
                    client.test_live_jitter_floor_ms()
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    };
    floor(10).await;
    // The headset goes (Bluetooth takes over): 20 ms now, in the same session.
    h.client.route_changed(Route::Bluetooth, true);
    floor(20).await;
    // Back on the headset: never lowered mid-session (the next join takes 10 again).
    h.client.route_changed(Route::Headset, false);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.client.test_live_jitter_floor_ms(), Some(20));
    assert_eq!(h.states().len(), i + 1, "no rejoin: {:?}", h.states());
    assert_eq!(h.worker.placements().await, 1);
    h.leave().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reconnect_backs_off_then_gives_up() {
    let _g = SERIAL.lock().await;
    let opts = ClientOptions {
        give_up: Duration::from_secs(6),
        ..ClientOptions::default()
    };
    let h = H::with(opts, None).await;
    h.client
        .join_signed_in("app-sess".into(), common::SHOW.into());
    h.live(0, LIVE_IN).await;
    h.worker.failing.store(true, Ordering::SeqCst);
    h.proxy.drop_all();
    assert_eq!(h.stopped(Duration::from_secs(15)).await, StopReason::GaveUp);
    // Tries at 0, 0.5, 1.5 and 3.5 s; the next wait (4 s) would pass the 6 s budget.
    let times = h.worker.join_times.lock().unwrap().clone();
    assert_eq!(times.len(), 5, "{times:?}");
    let gaps: Vec<f64> = times[1..]
        .windows(2)
        .map(|w| (w[1] - w[0]).as_secs_f64())
        .collect();
    for (gap, want) in gaps.iter().zip([0.5, 1.0, 2.0]) {
        assert!((gap - want).abs() < 0.3, "gaps {gaps:?}");
    }
    let attempts: Vec<u32> = h
        .states()
        .iter()
        .filter_map(|s| match s {
            ClientState::Reconnecting { attempt } => Some(*attempt),
            _ => None,
        })
        .collect();
    assert_eq!(attempts, vec![1, 2, 3, 4]);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(h.worker.join_times.lock().unwrap().len(), 5);
}

/// Live, then the media path blocked and the control socket dropped: the reconnect's media times
/// out (2 s window).
async fn blocked_reconnect(h: &H) -> usize {
    h.join();
    let i = h.live(0, LIVE_IN).await;
    h.client.set_test_net(TestNet::BlockAll);
    h.proxy.drop_all();
    h.reconnecting(i + 1, Duration::from_secs(3)).await
}

fn short_window() -> ClientOptions {
    ClientOptions {
        connect_window: Duration::from_secs(2),
        ..ClientOptions::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reconnect_media_timeout_after_network_change_retries_once() {
    let _g = SERIAL.lock().await;
    let h = H::with(short_window(), None).await;
    blocked_reconnect(&h).await;
    // The network changes while the reconnect runs: its media timeout gets one more try.
    h.client.network_changed();
    assert_eq!(
        h.stopped(Duration::from_secs(15)).await,
        StopReason::MediaBlocked
    );
    assert_eq!(h.worker.placements().await, 3, "{:?}", h.states());
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(h.worker.placements().await, 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reconnect_media_timeout_without_network_change_is_blocked() {
    let _g = SERIAL.lock().await;
    let h = H::with(short_window(), None).await;
    blocked_reconnect(&h).await;
    assert_eq!(
        h.stopped(Duration::from_secs(10)).await,
        StopReason::MediaBlocked
    );
    assert_eq!(h.worker.placements().await, 2, "{:?}", h.states());
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(h.worker.placements().await, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn headset_lost_during_a_rejoin_raises_the_new_sessions_floor() {
    let _g = SERIAL.lock().await;
    let h = H::new().await;
    h.client.route_changed(Route::Headset, false);
    h.client.set_network(NetworkKind::Wired);
    h.join();
    let i = h.live(0, LIVE_IN).await;
    // A rejoin; once its Hello reached the node it has read its (wired) floor.
    h.client.network_changed();
    let r = h.reconnecting(i + 1, Duration::from_secs(3)).await;
    let deadline = Instant::now() + Duration::from_secs(3);
    while h.proxy.conn_log(1).is_empty() {
        assert!(Instant::now() < deadline, "no second Hello");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    h.client.route_changed(Route::Bluetooth, true);
    h.live(r + 1, Duration::from_secs(5)).await;
    assert_eq!(h.client.test_jitter(), Some(JitterConfig::WIRED));
    let deadline = Instant::now() + Duration::from_secs(1);
    while h.client.test_live_jitter_floor_ms() != Some(20) {
        assert!(
            Instant::now() < deadline,
            "floor {:?}",
            h.client.test_live_jitter_floor_ms()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    h.leave().await;
}
