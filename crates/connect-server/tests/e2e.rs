//! End-to-end release gates through the real path: headless test clients (str0m WebRTC, Opus mono
//! 32 kbit/s 10 ms FEC uplink) against an in-process node, chirp probes in, matched-filter detection
//! on what each listener decodes.
//!
//! - Isolation (channels and private calls): zero tolerance. Any detection at a listener who must
//!   not hear, or a signal above -60 dBFS RMS there (the detector is amplitude-invariant, so the
//!   level is checked as well), fails. An allowed listener may miss at most 10% of bursts.
//! - Latency: 60 bursts A to B, talker phase swept across the server tick (the budget assumes a
//!   random-phase talker). Latency = onset decoded at arrival minus capture time of the onset sample
//!   (the client's fixed 20 ms playout buffer subtracted), the spike's definition. p95 must be within
//!   `server_path_p95_ms` from `tests/latency-budget.toml`; a missed burst counts as over budget.
//! - Loss (Review Focus 5): 5% of A's packets dropped at random, B still detects 90%, no sample
//!   outside [-1, 1].
//!
//! Talkers always run one at a time: `detect_onsets` merges overlapping probes of the same period.
//! The tests take one lock so they never compete for the CPU with each other (timing gates).

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use chirp::{DetectorConfig, SignalParams, detect_onsets};
use connect_proto::{
    CallState, Channel, ChannelId, ClientMsg, KeyAction, MemberConfig, MemberKind, ServerMsg,
    ShowConfig,
};
use connect_server::{StaticShowSource, TestNode};
use connect_testclient::{PLAYOUT_BUFFER, TestClient, sign_test_token, test_claims};

const RATE: u32 = 48_000;
const SHOW: &str = "s_e2e";
const ORG: &str = "o_e2e";
const A: &str = "mb_a";
const B: &str = "mb_b";
const C: &str = "mb_c";
const D: &str = "mb_d";
/// An allowed listener may miss at most this fraction of bursts.
const MAX_MISS: f64 = 0.10;
/// A listener who must not hear stays below this RMS (per 100 ms window).
const LEAK_DBFS: f64 = -60.0;
/// A detection belongs to a burst when it arrives this soon after the burst's capture.
const MATCH_WINDOW: Duration = Duration::from_millis(250);

/// The probe: the measurement contract's burst, bed and gates, at a 500 ms cadence.
fn probe() -> SignalParams {
    SignalParams {
        period_ms: 500.0,
        ..SignalParams::default()
    }
}

/// One e2e test at a time (each runs on its own runtime; tokio's mutex works across them).
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn assign(channel: ChannelId, talk: bool, listen: bool) -> connect_proto::Assign {
    connect_proto::Assign {
        channel,
        talk,
        listen,
        level_db: 0.0,
        pan: 0.0,
    }
}

fn member(id: &str, assigns: Vec<connect_proto::Assign>) -> MemberConfig {
    MemberConfig {
        id: id.into(),
        kind: MemberKind::Person,
        person: Some(format!("p_{id}")),
        name: id.into(),
        assigns,
        role: None,
        feeds: vec![],
        ifb_talk: vec![],
        controller: false,
        all_talk: false,
        tally_pin: None,
    }
}

/// Three channels, four members. Who hears whom:
///
/// | talker@ch | listeners of ch | hears          |
/// |-----------|-----------------|----------------|
/// | A@1       | A, B            | B (not self)   |
/// | A@2       | C               | C              |
/// | B@3       | D               | D              |
/// | C@1       | A, B            | A, B           |
/// | D@2       | C               | C              |
fn show() -> ShowConfig {
    ShowConfig {
        show: SHOW.into(),
        org: ORG.into(),
        name: "E2E".into(),
        version: 1,
        channels: (1..=3)
            .map(|id| Channel {
                id,
                name: format!("Ch {id}"),
                color: "#336699".into(),
            })
            .collect(),
        members: vec![
            member(A, vec![assign(1, true, true), assign(2, true, false)]),
            member(B, vec![assign(1, false, true), assign(3, true, false)]),
            member(C, vec![assign(1, true, false), assign(2, false, true)]),
            member(D, vec![assign(2, true, false), assign(3, false, true)]),
        ],
        feeds: vec![],
        ifbs: vec![],
        ifb_duck_db: connect_proto::DEFAULT_DUCK_DB,
    }
}

/// (talker, channel, members who must hear it). Everyone else, the talker included, must not.
const TALKS: [(&str, ChannelId, &[&str]); 5] = [
    (A, 1, &[B]),
    (A, 2, &[C]),
    (B, 3, &[D]),
    (C, 1, &[A, B]),
    (D, 2, &[C]),
];

/// A node for one test; dropping it shuts the node down.
async fn node() -> TestNode {
    let shows = Arc::new(StaticShowSource::new(vec![show()]));
    connect_server::run_for_test(shows, common::verifier()).await
}

async fn join(ws: std::net::SocketAddr, member: &str) -> TestClient {
    let token = sign_test_token(test_claims(member, SHOW, ORG));
    TestClient::join(ws, &token)
        .await
        .unwrap_or_else(|e| panic!("{member} joins: {e:#}"))
}

/// Plays `bursts` probe bursts from `talker` (phase `phase` against its 10 ms grid), then stops.
/// Returns the capture time of every burst onset.
async fn talk(talker: &TestClient, bursts: usize, phase: Duration) -> Vec<Instant> {
    let p = probe();
    let planned = talker.start_probe_at_phase(p, phase);
    assert!(planned.len() >= bursts, "probe plans {bursts} bursts");
    let burst = Duration::from_secs_f64(p.burst_ms / 1000.0);
    let last = planned[bursts - 1] + burst + Duration::from_millis(20);
    tokio::time::sleep_until(last.into()).await;
    talker.stop_probe();
    let emits = planned[..bursts].to_vec();
    let sent = talker.probe_emitted();
    for e in &emits {
        assert!(sent.contains(e), "every planned burst went out");
    }
    // Let the last frames through the server before the caller releases the key.
    tokio::time::sleep(Duration::from_millis(100)).await;
    emits
}

/// What one listener got over `[from, to)`.
#[derive(Debug)]
struct Heard {
    /// Per burst: latency (arrival of the decoded onset minus its capture), `None` when missed.
    latency: Vec<Option<Duration>>,
    /// Detections that belong to no burst.
    stray: usize,
    /// Every detection.
    detections: usize,
    /// Loudest 100 ms window, dBFS RMS (`-inf` for digital silence).
    max_rms_dbfs: f64,
    /// Largest |sample|.
    peak: f32,
    /// Received audio over the window as a fraction of the window's length.
    coverage: f64,
}

impl Heard {
    fn detected(&self) -> usize {
        self.latency.iter().filter(|l| l.is_some()).count()
    }
}

fn listen(l: &TestClient, from: Instant, to: Instant, emits: &[Instant]) -> Heard {
    let p = probe();
    let (samples, _) = l.received();
    let lo = l.index_at(from).min(samples.len());
    let hi = l.index_at(to).min(samples.len());
    let coverage = (hi - lo) as f64 / RATE as f64 / to.duration_since(from).as_secs_f64();
    let window = &samples[lo..hi];
    let onsets = detect_onsets(window, &p, &DetectorConfig::default(), RATE);
    // Arrival of each decoded onset (played time minus the fixed playout buffer).
    let arrivals: Vec<Instant> = onsets
        .iter()
        .map(|s| {
            l.played_at(lo as f64 + s * RATE as f64)
                .expect("onset inside the recording")
                - PLAYOUT_BUFFER
        })
        .collect();
    let mut used = vec![false; arrivals.len()];
    let latency = emits
        .iter()
        .map(|&e| {
            let hit = arrivals
                .iter()
                .enumerate()
                .find(|&(i, &a)| !used[i] && a >= e && a.duration_since(e) < MATCH_WINDOW);
            hit.map(|(i, &a)| {
                used[i] = true;
                a.duration_since(e)
            })
        })
        .collect();
    let rms_window = RATE as usize / 10;
    let max_rms = window
        .chunks(rms_window)
        .map(|c| (c.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / c.len() as f64).sqrt())
        .fold(0.0f64, f64::max);
    Heard {
        latency,
        stray: used.iter().filter(|u| !**u).count(),
        detections: onsets.len(),
        max_rms_dbfs: 20.0 * max_rms.log10(),
        peak: window.iter().fold(0.0f32, |m, v| m.max(v.abs())),
        coverage,
    }
}

/// Checks every listener for one talk: `hear` must detect at least 90%, everyone else nothing.
fn check(what: &str, listeners: &[&TestClient], hear: &[&str], heard: &[Heard], bursts: usize) {
    for (l, h) in listeners.iter().zip(heard) {
        let m = l.member();
        println!(
            "{what}: {m} detected {}/{bursts} (detections {}, stray {}), max RMS {:.1} dBFS, peak {:.3}, coverage {:.0}%",
            h.detected(),
            h.detections,
            h.stray,
            h.max_rms_dbfs,
            h.peak,
            100.0 * h.coverage
        );
        assert!(!l.closed(), "{what}: {m} is still connected");
        if hear.contains(&m) {
            let missed = bursts - h.detected();
            assert!(
                missed as f64 <= MAX_MISS * bursts as f64,
                "{what}: {m} must hear, missed {missed}/{bursts}"
            );
            assert_eq!(h.stray, 0, "{what}: {m} detected bursts nobody sent");
        } else {
            // Silence only counts if the listener was receiving the whole time.
            assert!(
                h.coverage >= 0.9,
                "{what}: {m} must not hear, but received only {:.0}% of the window",
                100.0 * h.coverage
            );
            assert_eq!(
                h.detections, 0,
                "{what}: {m} must not hear, {} detections",
                h.detections
            );
            assert!(
                h.max_rms_dbfs <= LEAK_DBFS,
                "{what}: {m} must not hear, signal {:.1} dBFS RMS",
                h.max_rms_dbfs
            );
        }
    }
}

async fn key(c: &TestClient, channel: ChannelId, action: KeyAction) {
    c.send(ClientMsg::Key { channel, action }).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn party_line_isolation_through_codec() {
    let _serial = SERIAL.lock().await;
    let node = node().await;
    let ws = node.ws;
    let mut clients = Vec::new();
    for m in [A, B, C, D] {
        clients.push(join(ws, m).await);
    }
    let by = |m: &str| clients.iter().find(|c| c.member() == m).unwrap();
    let all: Vec<&TestClient> = clients.iter().collect();
    const BURSTS: usize = 10;

    // A keys ch1 first (B hears, C and D must not), then every member in turn on every channel it
    // may talk on.
    for (talker, ch, hear) in TALKS {
        let t = by(talker);
        let from = Instant::now();
        key(t, ch, KeyAction::Down).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let emits = talk(t, BURSTS, Duration::ZERO).await;
        key(t, ch, KeyAction::Up).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let to = Instant::now();
        let heard: Vec<Heard> = all.iter().map(|l| listen(l, from, to, &emits)).collect();
        check(&format!("{talker}@ch{ch}"), &all, hear, &heard, BURSTS);
    }

    // The second talk gate: A sends audio with no key down (a client that ignores its own gate).
    // The mixer must ignore it: nobody hears anything, A included.
    let a = by(A);
    let from = Instant::now();
    let emits = talk(a, BURSTS, Duration::ZERO).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let to = Instant::now();
    let heard: Vec<Heard> = all.iter().map(|l| listen(l, from, to, &emits)).collect();
    check("A unkeyed", &all, &[], &heard, BURSTS);
}

#[tokio::test(flavor = "multi_thread")]
async fn private_call_isolation() {
    let _serial = SERIAL.lock().await;
    let node = node().await;
    let ws = node.ws;
    let a = join(ws, A).await;
    let mut b = join(ws, B).await;
    let c = join(ws, C).await;
    let d = join(ws, D).await;
    const BURSTS: usize = 20;

    a.send(ClientMsg::CallStart { to: b.session() }).await;
    let call = match b
        .wait_for(Duration::from_secs(5), |m| {
            matches!(m, ServerMsg::CallIncoming { .. })
        })
        .await
    {
        ServerMsg::CallIncoming { call, from } => {
            assert_eq!(from, a.session());
            call
        }
        _ => unreachable!(),
    };
    b.send(ClientMsg::CallAnswer { call }).await;
    let mut a = a;
    a.wait_for(
        Duration::from_secs(5),
        |m| matches!(m, ServerMsg::CallUpdate { call: c, state: CallState::Active } if *c == call),
    )
    .await;

    let from = Instant::now();
    a.send(ClientMsg::CallKey { call, down: true }).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let emits = talk(&a, BURSTS, Duration::ZERO).await;
    a.send(ClientMsg::CallKey { call, down: false }).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let to = Instant::now();
    let all = [&a, &b, &c, &d];
    let heard: Vec<Heard> = all.iter().map(|l| listen(l, from, to, &emits)).collect();
    check("A calls B", &all, &[B], &heard, BURSTS);
}

/// `server_path_p95_ms` from `tests/latency-budget.toml`.
fn budget_ms() -> f64 {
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
            (k.trim() == "server_path_p95_ms").then(|| v.trim().parse::<f64>().ok())?
        })
        .expect("server_path_p95_ms in tests/latency-budget.toml")
}

/// Nearest-rank percentile of `ms` (sorted ascending, missed bursts as +inf).
fn percentile(ms: &[f64], q: f64) -> f64 {
    let rank = ((q * ms.len() as f64).ceil() as usize).clamp(1, ms.len());
    ms[rank - 1]
}

#[tokio::test(flavor = "multi_thread")]
async fn server_path_latency_within_budget() {
    let _serial = SERIAL.lock().await;
    let node = node().await;
    let ws = node.ws;
    let a = join(ws, A).await;
    let b = join(ws, B).await;
    // 10 talker phases, 0.5 ms to 9.5 ms against the 10 ms grid (so uniformly across the server
    // tick, whatever its offset), 6 bursts each. Between phases the talker is silent for 1 s, so
    // the server's jitter buffer goes idle and drains back to its floor.
    const PHASES: usize = 10;
    const PER_PHASE: usize = 6;
    let from = Instant::now();
    key(&a, 1, KeyAction::Down).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut emits = Vec::new();
    for i in 0..PHASES {
        let phase = Duration::from_micros(500 + 1000 * i as u64);
        emits.extend(talk(&a, PER_PHASE, phase).await);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    key(&a, 1, KeyAction::Up).await;
    let to = Instant::now();
    let heard = listen(&b, from, to, &emits);

    let mut ms: Vec<f64> = heard
        .latency
        .iter()
        .map(|l| l.map_or(f64::INFINITY, |d| d.as_secs_f64() * 1000.0))
        .collect();
    let per_phase: Vec<String> = ms
        .chunks(PER_PHASE)
        .map(|c| {
            let v: Vec<String> = c.iter().map(|x| format!("{x:.1}")).collect();
            v.join(" ")
        })
        .collect();
    ms.sort_by(f64::total_cmp);
    let (p50, p95, max) = (
        percentile(&ms, 0.5),
        percentile(&ms, 0.95),
        ms[ms.len() - 1],
    );
    let budget = budget_ms();
    println!(
        "server path latency: p50 {p50:.2} ms, p95 {p95:.2} ms, max {max:.2} ms, n {} detected {} \
         (budget p95 {budget} ms)",
        ms.len(),
        heard.detected()
    );
    for (i, row) in per_phase.iter().enumerate() {
        println!("  phase {}.5 ms: {row}", i);
    }
    assert_eq!(ms.len(), PHASES * PER_PHASE);
    assert!(
        heard.detected() >= 57,
        "B detected {}/60 bursts (at least 57)",
        heard.detected()
    );
    assert!(
        p95 <= budget,
        "server path p95 {p95:.2} ms over the {budget} ms budget (p50 {p50:.2})"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn loss_5pct_still_intelligible() {
    let _serial = SERIAL.lock().await;
    let node = node().await;
    let ws = node.ws;
    let a = join(ws, A).await;
    let b = join(ws, B).await;
    const BURSTS: usize = 60;
    a.set_send_loss(0.05);
    let from = Instant::now();
    key(&a, 1, KeyAction::Down).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let emits = talk(&a, BURSTS, Duration::ZERO).await;
    key(&a, 1, KeyAction::Up).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let to = Instant::now();
    let (sent, dropped) = a.send_stats();
    let loss = dropped as f64 / sent as f64;
    println!(
        "A sent {sent} audio packets, dropped {dropped} ({:.1}%)",
        100.0 * loss
    );
    assert!(
        (0.03..=0.07).contains(&loss),
        "the client dropped about 5% ({dropped}/{sent})"
    );
    let heard = listen(&b, from, to, &emits);
    check(
        "5% loss A@ch1",
        &[&b],
        &[B],
        std::slice::from_ref(&heard),
        BURSTS,
    );
    // Review Focus 5 on the real path: the jitter buffer never grows past its 30 ms cap.
    let extra = node.stats.max_jitter_extra.load(Ordering::Relaxed);
    println!("5% loss: largest server jitter-buffer extra delay {extra} frames (cap 3)");
    assert!(extra <= 3, "jitter buffer grew to {extra} frames");
    let (all, _) = b.received();
    let worst = all.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    assert!(
        all.iter().all(|v| (-1.0..=1.0).contains(v)),
        "B got a sample outside [-1, 1] (peak {worst})"
    );
}
