//! The on-device latency probe end to end (plan Task 12): two `ConnectClient`s on an in-process
//! node (`connect_server::run_for_test`), each placed by its own mock Connect Worker (wiremock,
//! fresh test tokens) and driven by a software device on its `AudioPort` through the C ABI
//! (`PortDevice`, 240-frame cycles on absolute deadlines, a 440 Hz "mic" that must never be sent).
//!
//! Show: channels 1 and 2. `mb_pa` talks on channel 1 and listens on 2; `mb_pb` talks on 2 and
//! listens on 1. A probes on 1, B on 2 a second later (a 1000 ms phase), each recording the other;
//! both run about 60 s, then `pair` gives each direction (decision 17's model: emitted = capture
//! host time of the onset - input latency, heard = render host time + output latency, both on the
//! node's clock). Budget: `core_path_p95_ms` from `tests/latency-budget.toml` (WIRED jitter, 5 ms
//! device).

#[path = "../../connect-server/tests/common/mod.rs"]
mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use connect_core::audio::{JitterConfig, PortDevice, RATE};
use connect_core::client::{ClientListener, ClientState, ConnectClient, NetworkKind, Route};
use connect_core::panel::{PanelInput, PanelSnapshot};
use connect_core::probe::{PairStats, ProbeReport, pair};
use connect_proto::{Channel, MemberConfig, ShowConfig};
use connect_server::{StaticShowSource, TestNode};
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const A: &str = "mb_pa";
const B: &str = "mb_pb";
/// Each probe runs this long; B starts this much after A.
const RUN: Duration = Duration::from_secs(60);
const PHASE: Duration = Duration::from_millis(1000);

/// One test at a time: each runs a node, real-time threads and two devices.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn member(id: &str, assigns: Vec<connect_proto::Assign>) -> MemberConfig {
    common::member(id, id, assigns)
}

fn show() -> ShowConfig {
    let a = common::assign;
    ShowConfig {
        show: common::SHOW.into(),
        org: common::ORG.into(),
        name: "Probe".into(),
        version: 1,
        channels: (1..=2)
            .map(|id| Channel {
                id,
                name: format!("Ch {id}"),
                color: "#336699".into(),
            })
            .collect(),
        members: vec![
            member(A, vec![a(1, true, false), a(2, false, true)]),
            member(B, vec![a(2, true, false), a(1, false, true)]),
        ],
        feeds: vec![],
        ifbs: vec![],
        ifb_duck_db: connect_proto::DEFAULT_DUCK_DB,
        slug: None,
    }
}

/// `core_path_p95_ms` from `tests/latency-budget.toml`.
fn core_budget_ms() -> f64 {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/latency-budget.toml"
    );
    let text = std::fs::read_to_string(path).expect("tests/latency-budget.toml");
    text.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == "core_path_p95_ms").then(|| v.trim().parse::<f64>().ok())?
        })
        .expect("core_path_p95_ms in tests/latency-budget.toml")
}

#[derive(Default)]
struct Rec {
    states: Mutex<Vec<ClientState>>,
}

impl ClientListener for Rec {
    fn on_state(&self, state: ClientState) {
        self.states.lock().unwrap().push(state);
    }
    fn on_panel(&self, _: PanelSnapshot) {}
    fn on_rejoin(&self, _: String, _: String) {}
}

/// A 440 Hz tone at -20 dBFS: the "mic", which probe mode must never send.
fn mic() -> connect_core::audio::Source {
    let mut phase = 0f32;
    Box::new(move |out: &mut [f32]| {
        for x in out {
            *x = 0.1 * phase.sin();
            phase = (phase + 2.0 * std::f32::consts::PI * 440.0 / RATE as f32)
                % (2.0 * std::f32::consts::PI);
        }
    })
}

/// One member: its mock Worker, client and device.
struct Side {
    _worker: MockServer,
    rec: Arc<Rec>,
    client: Arc<ConnectClient>,
    _dev: PortDevice,
}

impl Side {
    async fn join(node: &TestNode, id: &str) -> Side {
        let worker = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/guest"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "node": format!("http://{}", node.ws),
                "token": common::token(id),
                "ice": [],
            })))
            .mount(&worker)
            .await;
        let rec = Arc::new(Rec::default());
        let client = ConnectClient::new(worker.uri(), rec.clone());
        let dev = PortDevice::start(client.audio_port(), 240, mic());
        // The wired floor (wired network, wired route), as the budget assumes.
        client.set_network(NetworkKind::Wired);
        client.route_changed(Route::Headset, false);
        client.join_guest("probecode".into(), id.into(), None);
        let s = Side {
            _worker: worker,
            rec,
            client,
            _dev: dev,
        };
        s.wait("Live", Duration::from_secs(30), |s| {
            matches!(s, ClientState::Live { .. })
        })
        .await;
        assert_eq!(s.client.test_jitter(), Some(JitterConfig::WIRED));
        s
    }

    async fn wait(&self, what: &str, t: Duration, pred: impl Fn(&ClientState) -> bool) {
        let deadline = Instant::now() + t;
        loop {
            if self.rec.states.lock().unwrap().iter().any(&pred) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{what} not within {t:?}: {:?}",
                self.rec.states.lock().unwrap()
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// Waits until the local talk gate is `on`.
    async fn tx(&self, on: bool, t: Duration, what: &str) {
        let deadline = Instant::now() + t;
        while self.client.test_tx() != on {
            assert!(
                Instant::now() < deadline,
                "{what}: tx not {on} within {t:?}"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn probe_stop(&self) -> Option<ProbeReport> {
        let c = self.client.clone();
        tokio::task::spawn_blocking(move || c.probe_stop())
            .await
            .unwrap()
    }
}

async fn node() -> TestNode {
    let shows = Arc::new(StaticShowSource::new(vec![show()]));
    connect_server::run_for_test(shows, common::verifier()).await
}

fn summary(r: &ProbeReport) -> String {
    format!(
        "emitted {} heard {} rtt p50 {:.2} ms jitter p95 {} ms underruns {} route {} network {} \
         path {} {:.1} s",
        r.emitted_node_ms.len(),
        r.heard_node_ms.len(),
        r.rtt_ms_p50,
        r.jitter_target_ms_p95,
        r.underruns,
        r.route,
        r.network,
        r.media_path,
        r.seconds
    )
}

/// Which of the talker's bursts (by index) the listener never heard, and the listener's heard span
/// relative to the talker's first emission: what a miss was (a burst before the listener started
/// or after it stopped, or one lost mid-run).
fn misses(talker: &ProbeReport, listener: &ProbeReport) -> String {
    let e0 = talker.emitted_node_ms.first().copied().unwrap_or(0.0);
    let missed: Vec<String> = talker
        .emitted_node_ms
        .iter()
        .enumerate()
        .filter(|&(_, &e)| {
            !listener
                .heard_node_ms
                .iter()
                .any(|&h| h >= e && h < e + 1000.0)
        })
        .map(|(i, &e)| format!("#{i} at {:.0} ms", e - e0))
        .collect();
    let span = |v: &[f64]| {
        v.first().zip(v.last()).map_or("none".to_owned(), |(a, b)| {
            format!("{:.0}..{:.0} ms", a - e0, b - e0)
        })
    };
    format!(
        "missed [{}], heard {}",
        missed.join(", "),
        span(&listener.heard_node_ms)
    )
}

/// One direction against the budget. Every failure names the listener's jitter target and render
/// underruns, which move the result in 10 ms steps.
fn check(dir: &str, s: &PairStats, listener: &ProbeReport, why: &str, budget: f64) {
    let cause = format!(
        "listener jitter p95 {} ms, render underruns {}",
        listener.jitter_target_ms_p95, listener.underruns
    );
    println!(
        "{dir}: n {} missed {} p50 {:.2} ms p95 {:.2} ms max {:.2} ms (budget p95 {budget} ms); \
         {cause}; {why}",
        s.n, s.missed, s.p50_ms, s.p95_ms, s.max_ms
    );
    assert!(
        s.n >= 27,
        "{dir}: {} bursts paired, want >= 27; {cause}",
        s.n
    );
    let total = f64::from(s.n + s.missed);
    assert!(
        f64::from(s.missed) <= 0.10 * total,
        "{dir}: {} of {total} missed; {cause}; {why}",
        s.missed
    );
    assert!(
        s.p95_ms <= budget,
        "{dir}: p95 {:.2} ms over {budget} ms; {cause}",
        s.p95_ms
    );
    // The listener's jitter target is diagnostic only (final review I2): it is printed above and
    // named in every failure (`cause`), never asserted. The steady WIRED target is the floor + 10
    // (a drain to the floor underruns on the next pop, Task 12 fix round 1); a hosted runner's
    // stalls hold it higher for seconds without moving the measured latency, which is what this
    // test judges.
    let steady = JitterConfig::WIRED.min_ms + 10;
    if listener.jitter_target_ms_p95 > f64::from(steady) {
        println!(
            "{dir}: note: listener jitter p95 {} ms above the steady {steady} ms (diagnostic)",
            listener.jitter_target_ms_p95
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn probe_pairs_both_directions_within_budget() {
    let _serial = SERIAL.lock().await;
    let node = node().await;
    let a = Side::join(&node, A).await;
    let b = Side::join(&node, B).await;

    a.client.probe_start(Some(1));
    tokio::time::sleep(PHASE).await;
    b.client.probe_start(Some(2));
    a.tx(true, Duration::from_secs(5), "A's probe latch").await;
    b.tx(true, Duration::from_secs(5), "B's probe latch").await;
    // A runs RUN + PHASE, B runs RUN: each records past the other's last burst.
    tokio::time::sleep(RUN).await;
    let ra = a.probe_stop().await.expect("A's report");
    let rb = b.probe_stop().await.expect("B's report");
    // Out of probe mode: the latch is gone.
    a.tx(false, Duration::from_secs(1), "A after probe_stop")
        .await;
    b.tx(false, Duration::from_secs(1), "B after probe_stop")
        .await;
    println!("A: {}", summary(&ra));
    println!("B: {}", summary(&rb));
    for r in [&ra, &rb] {
        assert_eq!(
            (r.route.as_str(), r.network.as_str(), r.media_path.as_str()),
            ("headset", "wired", "direct")
        );
        assert!(r.rtt_ms_p50 > 0.0, "no pong during the probe");
        assert!(r.seconds >= RUN.as_secs_f64());
    }
    let budget = core_budget_ms();
    check("A -> B", &pair(&ra, &rb), &rb, &misses(&ra, &rb), budget);
    check("B -> A", &pair(&rb, &ra), &ra, &misses(&rb, &ra), budget);
}

/// Probe mode keys only its channel, refuses every other key, and its latch never outlives it.
#[tokio::test(flavor = "multi_thread")]
async fn probe_latch_never_outlives_probe_mode() {
    let _serial = SERIAL.lock().await;
    let node = node().await;
    let a = Side::join(&node, A).await;
    let t = Duration::from_secs(5);

    // A key held before probe mode is released by it; keys are refused while it runs.
    a.client.input(PanelInput::Latch { channel: 1 });
    a.tx(true, t, "manual latch").await;
    a.client.probe_start(None);
    a.tx(false, t, "probe_start releases every key").await;
    a.client.input(PanelInput::Latch { channel: 1 });
    a.client.input(PanelInput::AllLatch);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!a.client.test_tx(), "a key was taken in probe mode");
    a.probe_stop().await.expect("report");
    assert!(!a.client.test_probing());

    // Normal use again: a latch works, and probe mode with a channel latches it, then lets go.
    a.client.input(PanelInput::Latch { channel: 1 });
    a.tx(true, t, "latch after probe mode").await;
    a.client.input(PanelInput::Latch { channel: 1 });
    a.tx(false, t, "unlatch").await;
    a.client.probe_start(Some(1));
    a.tx(true, t, "probe latch").await;
    assert!(a.client.test_probing());
    a.probe_stop().await.expect("report");
    a.tx(false, Duration::from_secs(1), "probe_stop unlatches")
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!a.client.test_tx(), "the probe latch came back");

    // Leaving in probe mode lets go too; a stop after it still gives the report.
    a.client.probe_start(Some(1));
    a.tx(true, t, "probe latch again").await;
    a.client.leave();
    a.tx(false, Duration::from_secs(1), "leave unlatches").await;
    assert!(a.probe_stop().await.is_some());
    // No probe running: nothing to report.
    assert!(a.probe_stop().await.is_none());
}
