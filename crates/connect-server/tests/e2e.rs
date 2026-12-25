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
//! - Phase 1 (feeds, IFB, pro keys), same zero-tolerance rules with positive controls: a feed reaches
//!   only its assigned listeners (never its publisher), also after a mic kill of the publisher; an
//!   IFB only its talent; the IFB ducks the talent's feed 12 +/- 1.5 dB and lets go within 50 ms;
//!   all-talk reaches every listener of each talk channel; a mic kill silences a latched talker.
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
use connect_testclient::{FRAME, PLAYOUT_BUFFER, TestClient, sign_test_token, test_claims};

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
        slug: None,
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
        // Which bursts a listener who must hear missed tells warm-up (the first ones) from a
        // stall (a run) from scattered loss.
        let missed_at = if hear.contains(&m) {
            let at: Vec<usize> = (0..h.latency.len())
                .filter(|&i| h.latency[i].is_none())
                .collect();
            format!("missed {at:?}, ")
        } else {
            String::new()
        };
        println!(
            "{what}: {m} detected {}/{bursts} ({missed_at}detections {}, stray {}), max RMS {:.1} dBFS, peak {:.3}, coverage {:.0}%",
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

/// The harness itself: on loopback every downlink frame the node sends arrives. (Before the test
/// client read its socket without a timed receive, Windows dropped a datagram every few seconds per
/// client, and a frame lost inside a burst cost an isolation gate a detection.)
#[tokio::test(flavor = "multi_thread")]
async fn loopback_downlink_loses_no_frame() {
    let _serial = SERIAL.lock().await;
    let node = node().await;
    let mut clients = Vec::new();
    for m in [A, B, C, D] {
        clients.push(join(node.ws, m).await);
    }
    let from: Vec<(usize, u64)> = clients
        .iter()
        .map(|c| (c.received().0.len(), c.downlink_missing()))
        .collect();
    const LISTEN: Duration = Duration::from_secs(20);
    tokio::time::sleep(LISTEN).await;
    let frames = (LISTEN.as_millis() / 10) as usize;
    for (c, &(from, missing0)) in clients.iter().zip(&from) {
        let got = (c.received().0.len() - from) / FRAME;
        let missing = c.downlink_missing() - missing0;
        println!(
            "{}: {got} frames in {LISTEN:?}, {missing} missing",
            c.member()
        );
        assert!(
            got as f64 >= 0.95 * frames as f64,
            "{}: received {got} of {frames} frames",
            c.member()
        );
        assert_eq!(
            missing,
            0,
            "{}: downlink frames missing on loopback",
            c.member()
        );
    }
}

/// Precondition for connect-core's `MediaLost` (no downlink RTP for 3 s): while nobody talks, a
/// listener still gets a downlink packet for every 10 ms of RTP time (no gap, no DTX).
#[tokio::test(flavor = "multi_thread")]
async fn downlink_is_continuous_in_silence() {
    let _serial = SERIAL.lock().await;
    let node = node().await;
    let b = join(node.ws, B).await;
    let (from, missing0) = (b.received().0.len(), b.downlink_missing());
    let t0 = Instant::now();
    tokio::time::sleep(Duration::from_secs(10)).await;
    let elapsed = t0.elapsed();
    let got = (b.received().0.len() - from) / FRAME;
    let missing = b.downlink_missing() - missing0;
    let want = (elapsed.as_millis() / 10) as usize;
    println!("silence: {got} frames in {elapsed:?} (wall time holds {want}), {missing} missing");
    assert_eq!(
        missing, 0,
        "a gap in the downlink's RTP time while nobody talks"
    );
    // Every 10 ms of the wall time arrived (a few frames of slack for the window's edges).
    assert!(got + 3 >= want, "{got} frames in {want} frames of time");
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

// --- protocol v2 gates: feeds, IFB and pro keys through the real codec (phase 1 Task 3) ---

const PRO_SHOW: &str = "s_e2e_pro";
const P: &str = "mb_p";
const T: &str = "mb_t";
const E: &str = "mb_e";
/// The IFB duck the pro show sets, dB.
const DUCK_DB: f64 = -12.0;

/// Four channels, one feed, one IFB. Who may do what:
///
/// | member | channels (talk / listen)      | feed 1           | other                       |
/// |--------|-------------------------------|------------------|-----------------------------|
/// | A      | talk 1, 2, 3; listen 1 and 4  | -                | keys IFB 1; all-talk        |
/// | B      | listen 1                      | assigned         |                             |
/// | C      | listen 1                      | -                |                             |
/// | D      | listen 2                      | -                | controller                  |
/// | E      | listen 3                      | -                |                             |
/// | T      | listen 4                      | assigned         | IFB 1 talent                |
/// | P      | listen 4                      | assigned, publishes it | never hears its own feed |
fn pro_show() -> ShowConfig {
    let feed = |feed| connect_proto::FeedAssign {
        feed,
        level_db: 0.0,
        pan: 0.0,
    };
    let mut a = member(
        A,
        vec![
            assign(1, true, true),
            assign(2, true, false),
            assign(3, true, false),
            assign(4, false, true),
        ],
    );
    a.ifb_talk = vec![1];
    a.all_talk = true;
    let mut b = member(B, vec![assign(1, false, true)]);
    b.feeds = vec![feed(1)];
    let c = member(C, vec![assign(1, false, true)]);
    let mut d = member(D, vec![assign(2, false, true)]);
    d.controller = true;
    let e = member(E, vec![assign(3, false, true)]);
    let mut t = member(T, vec![assign(4, false, true)]);
    t.feeds = vec![feed(1)];
    let mut p = member(P, vec![assign(4, false, true)]);
    p.feeds = vec![feed(1)];
    ShowConfig {
        show: PRO_SHOW.into(),
        org: ORG.into(),
        name: "E2E pro".into(),
        version: 1,
        channels: (1..=4)
            .map(|id| Channel {
                id,
                name: format!("Ch {id}"),
                color: "#336699".into(),
            })
            .collect(),
        members: vec![a, b, c, d, e, t, p],
        feeds: vec![connect_proto::Feed {
            id: 1,
            name: "Program".into(),
            color: "#aa3300".into(),
            publisher: P.into(),
        }],
        ifbs: vec![connect_proto::Ifb {
            id: 1,
            name: "Talent".into(),
            talent: T.into(),
        }],
        ifb_duck_db: DUCK_DB as f32,
        slug: None,
    }
}

/// Every pro-show member, joined (P with a feed m-line), in the table's order.
async fn pro_clients() -> (TestNode, Vec<TestClient>) {
    let shows = Arc::new(StaticShowSource::new(vec![pro_show()]));
    let node = connect_server::run_for_test(shows, common::verifier()).await;
    let mut clients = Vec::new();
    for m in [A, B, C, D, E, T, P] {
        let token = sign_test_token(test_claims(m, PRO_SHOW, ORG));
        let c = if m == P {
            TestClient::join_with_feed(node.ws, &token).await
        } else {
            TestClient::join(node.ws, &token).await
        };
        clients.push(c.unwrap_or_else(|e| panic!("{m} joins: {e:#}")));
    }
    (node, clients)
}

fn by<'a>(clients: &'a [TestClient], m: &str) -> &'a TestClient {
    clients.iter().find(|c| c.member() == m).unwrap()
}

/// Publishes feed 1 from P and waits until the node says it is live.
async fn publish(p: &mut TestClient) {
    p.send(ClientMsg::FeedPublish { feed: 1, on: true }).await;
    p.wait_for(
        Duration::from_secs(5),
        |m| matches!(m, ServerMsg::FeedState { live } if live == &vec![1]),
    )
    .await;
}

/// Plays `bursts` probe bursts on P's feed track, then stops it. Returns the onset capture times.
async fn feed_talk(p: &TestClient, bursts: usize) -> Vec<Instant> {
    let pr = probe();
    let planned = p.start_feed_probe(pr);
    let burst = Duration::from_secs_f64(pr.burst_ms / 1000.0);
    let last = planned[bursts - 1] + burst + Duration::from_millis(20);
    tokio::time::sleep_until(last.into()).await;
    p.stop_feed();
    let sent = p.feed_emitted();
    for e in &planned[..bursts] {
        assert!(sent.contains(e), "every planned feed burst went out");
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    planned[..bursts].to_vec()
}

#[tokio::test(flavor = "multi_thread")]
async fn feed_isolation_through_codec() {
    let _serial = SERIAL.lock().await;
    let (_node, mut clients) = pro_clients().await;
    const BURSTS: usize = 10;
    let p = clients.iter_mut().find(|c| c.member() == P).unwrap();
    publish(p).await;
    let all: Vec<&TestClient> = clients.iter().collect();

    // B and T are assigned feed 1; everyone else (P itself included, though assigned) must not
    // hear it.
    let from1 = Instant::now();
    let emits1 = feed_talk(by(&clients, P), BURSTS).await;
    let to1 = Instant::now();

    // Spec 7 / R29: a mic kill never stops a feed. D (controller) kills P; the feed still reaches
    // exactly B and T. (Analysis waits until both halves are done: the feed's 3 s stall rule must
    // not see a gap the test made.)
    let p_session = by(&clients, P).session();
    by(&clients, D)
        .send(ClientMsg::MicKill { session: p_session })
        .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let from2 = Instant::now();
    let emits2 = feed_talk(by(&clients, P), BURSTS).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let to2 = Instant::now();

    let heard: Vec<Heard> = all.iter().map(|l| listen(l, from1, to1, &emits1)).collect();
    check("P feed 1", &all, &[B, T], &heard, BURSTS);
    let heard: Vec<Heard> = all.iter().map(|l| listen(l, from2, to2, &emits2)).collect();
    check("P feed 1 after a mic kill", &all, &[B, T], &heard, BURSTS);
}

/// Every burst detected (no 10% allowance) by each of `hear`.
fn check_all(what: &str, listeners: &[&TestClient], hear: &[&str], heard: &[Heard], bursts: usize) {
    check(what, listeners, hear, heard, bursts);
    for (l, h) in listeners.iter().zip(heard) {
        if hear.contains(&l.member()) {
            assert_eq!(
                h.detected(),
                bursts,
                "{what}: {} must hear every burst",
                l.member()
            );
        }
    }
}

/// A client that negotiates transport-cc (Chrome) sends padding-only RTP on its audio SSRCs when
/// it probes bandwidth, as the bitrate steps up at a talk onset: each padding packet takes the
/// next sequence number and repeats the previous RTP time. The node must treat those numbers as
/// no audio, never as lost frames: a voice or feed that probes is heard on every burst (the
/// browser e2e heard 9 of 15 before the node fix).
#[tokio::test(flavor = "multi_thread")]
async fn padding_probes_never_cost_a_burst() {
    let _serial = SERIAL.lock().await;
    let (_node, mut clients) = pro_clients().await;
    const BURSTS: usize = 15;
    const PADDING: usize = 3;
    let p = clients.iter_mut().find(|c| c.member() == P).unwrap();
    publish(p).await;
    for c in &clients {
        c.set_onset_padding(PADDING);
    }
    let all: Vec<&TestClient> = clients.iter().collect();

    // Feed first, right after publishing (a feed silent for 3 s is no longer live): P's program
    // feed, B and T assigned.
    let from = Instant::now();
    let emits = feed_talk(by(&clients, P), BURSTS).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let to = Instant::now();
    let heard: Vec<Heard> = all.iter().map(|l| listen(l, from, to, &emits)).collect();
    check_all("P feed 1 with padding", &all, &[B, T], &heard, BURSTS);

    // Voice: A on ch1 (B and C listen).
    let a = by(&clients, A);
    let from = Instant::now();
    key(a, 1, KeyAction::Down).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let emits = talk(a, BURSTS, Duration::ZERO).await;
    key(a, 1, KeyAction::Up).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let to = Instant::now();
    let heard: Vec<Heard> = all.iter().map(|l| listen(l, from, to, &emits)).collect();
    check_all("A@ch1 with padding", &all, &[B, C], &heard, BURSTS);
}

#[tokio::test(flavor = "multi_thread")]
async fn ifb_isolation_through_codec() {
    let _serial = SERIAL.lock().await;
    let (_node, clients) = pro_clients().await;
    const BURSTS: usize = 10;
    let all: Vec<&TestClient> = clients.iter().collect();
    let a = by(&clients, A);
    let from = Instant::now();
    a.send(ClientMsg::IfbKey {
        ifb: 1,
        action: KeyAction::Down,
    })
    .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let emits = talk(a, BURSTS, Duration::ZERO).await;
    a.send(ClientMsg::IfbKey {
        ifb: 1,
        action: KeyAction::Up,
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let to = Instant::now();
    let heard: Vec<Heard> = all.iter().map(|l| listen(l, from, to, &emits)).collect();
    check("A IFB 1", &all, &[T], &heard, BURSTS);
}

/// RMS of `samples`, dBFS.
fn rms_dbfs(samples: &[f32]) -> f64 {
    let ms = samples.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / samples.len() as f64;
    10.0 * ms.log10()
}

/// `l`'s received samples whose frames arrived in `[from, to)`.
fn window(l: &TestClient, from: Instant, to: Instant) -> Vec<f32> {
    let (samples, _) = l.received();
    let lo = l.index_at(from).min(samples.len());
    let hi = l.index_at(to).min(samples.len());
    samples[lo..hi].to_vec()
}

#[tokio::test(flavor = "multi_thread")]
async fn ifb_ducks_feed_through_codec() {
    let _serial = SERIAL.lock().await;
    let (_node, mut clients) = pro_clients().await;
    let p = clients.iter_mut().find(|c| c.member() == P).unwrap();
    publish(p).await;
    by(&clients, P).start_feed_tone(1000.0, -18.0);
    tokio::time::sleep(Duration::from_millis(700)).await;
    let t = by(&clients, T);
    let a = by(&clients, A);

    // Baseline, then A keys the IFB (A sends no audio: only the duck is measured) for 800 ms.
    let base_from = Instant::now();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let down = Instant::now();
    a.send(ClientMsg::IfbKey {
        ifb: 1,
        action: KeyAction::Down,
    })
    .await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    let up = Instant::now();
    a.send(ClientMsg::IfbKey {
        ifb: 1,
        action: KeyAction::Up,
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    by(&clients, P).stop_feed();

    let base = rms_dbfs(&window(t, base_from, down));
    let ducked = rms_dbfs(&window(t, down + Duration::from_millis(100), up));
    let fall = base - ducked;
    // Recovery: the first 10 ms frame after key up back within 1.5 dB of the baseline (and the
    // next three too), timed by its arrival.
    let (samples, _) = t.received();
    let start = t.index_at(up);
    let frame = 480;
    let ok = |i: usize| {
        samples
            .get(i..i + frame)
            .is_some_and(|f| (rms_dbfs(f) - base).abs() <= 1.5)
    };
    let back = (start..samples.len().saturating_sub(4 * frame))
        .step_by(frame)
        .find(|&i| (0..4).all(|k| ok(i + k * frame)))
        .expect("T's feed level recovers after key up");
    let arrived = t.played_at((back + frame - 1) as f64).unwrap() - PLAYOUT_BUFFER;
    let recovery = arrived.saturating_duration_since(up);
    println!(
        "IFB duck: feed tone at T {base:.1} dBFS, ducked {ducked:.1} dBFS (fall {fall:.2} dB, want 12 +/- 1.5); \
         back within 1.5 dB {:.1} ms after key up",
        recovery.as_secs_f64() * 1000.0
    );
    assert!(
        (fall - (-DUCK_DB)).abs() <= 1.5,
        "duck fell {fall:.2} dB, want 12 +/- 1.5"
    );
    assert!(
        recovery <= Duration::from_millis(50),
        "feed recovered {recovery:?} after key up (at most 50 ms)"
    );
    assert!(!t.closed() && !a.closed());
}

#[tokio::test(flavor = "multi_thread")]
async fn all_talk_heard_on_each_channel() {
    let _serial = SERIAL.lock().await;
    let (_node, clients) = pro_clients().await;
    const BURSTS: usize = 10;
    let all: Vec<&TestClient> = clients.iter().collect();
    let a = by(&clients, A);
    let from = Instant::now();
    a.send(ClientMsg::AllTalk {
        action: KeyAction::Down,
    })
    .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let emits = talk(a, BURSTS, Duration::ZERO).await;
    a.send(ClientMsg::AllTalk {
        action: KeyAction::Up,
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let to = Instant::now();
    let heard: Vec<Heard> = all.iter().map(|l| listen(l, from, to, &emits)).collect();
    // A talks on 1, 2 and 3: their listeners hear; T and P (channel 4, which A may only listen
    // to) and A itself must not.
    check("A all-talk", &all, &[B, C, D, E], &heard, BURSTS);
}

#[tokio::test(flavor = "multi_thread")]
async fn mic_kill_silences_latched_talker() {
    let _serial = SERIAL.lock().await;
    let (_node, clients) = pro_clients().await;
    let all: Vec<&TestClient> = clients.iter().collect();
    let a = by(&clients, A);
    let d = by(&clients, D);
    const BEFORE: usize = 6;
    let from = Instant::now();
    a.send(ClientMsg::Key {
        channel: 1,
        action: KeyAction::Latch,
    })
    .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    // Positive control: B and C hear A while it is latched.
    let p = probe();
    let planned = a.start_probe(p);
    let burst = Duration::from_secs_f64(p.burst_ms / 1000.0);
    tokio::time::sleep_until((planned[BEFORE - 1] + burst + Duration::from_millis(120)).into())
        .await;
    let killed_at = Instant::now();
    d.send(ClientMsg::MicKill {
        session: a.session(),
    })
    .await;
    let sent = Instant::now();
    // A keeps sending (its key still latched on its own panel, its client ignoring the kill).
    tokio::time::sleep(Duration::from_secs(3)).await;
    a.stop_probe();
    let to = Instant::now();
    let before: Vec<Instant> = planned[..BEFORE].to_vec();
    let heard: Vec<Heard> = all
        .iter()
        .map(|l| listen(l, from, killed_at, &before))
        .collect();
    check("A latched, before the kill", &all, &[B, C], &heard, BEFORE);
    let after = sent + Duration::from_millis(20);
    let after_emits: Vec<Instant> = planned
        .iter()
        .copied()
        .filter(|e| *e > after && *e < to)
        .collect();
    assert!(after_emits.len() >= 5, "A kept sending after the kill");
    let heard: Vec<Heard> = all
        .iter()
        .map(|l| listen(l, after, to, &after_emits))
        .collect();
    check("A after the kill", &all, &[], &heard, after_emits.len());
    assert!(!a.closed(), "a mic kill never disconnects");
}
