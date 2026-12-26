//! connect-core sessions against the real node (plan Task 2): an in-process node
//! (`connect_server::run_for_test`), headless test clients as the other crew, and core listeners on
//! a `SoftDevice` at 240 frames (5 ms IO cycles). Chirp probes in, matched-filter detection on
//! what the core's device rendered.
//!
//! Show: channels 1 and 2. `mb_tt` talks on 1, `mb_tt2` talks on 2 (test clients); `mb_c1` (core)
//! talks and listens on 1; `mb_c2` (core) listens on 2 only; `mb_tl` (test client) listens on 1.

// `Session::join` hands the audio pipe back by value on error (the plan's shared interface).
#![allow(clippy::result_large_err)]

#[path = "../../connect-server/tests/common/mod.rs"]
mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chirp::{DetectorConfig, SignalParams, detect_onsets};
use connect_core::audio::{
    AudioPipe, JitterConfig, RATE, SoftDevice, SoftRecording, Source, host_instant,
};
use connect_core::session::{CloseReason, JoinError, MediaOptions, Session, SessionEvent, TestNet};
use connect_proto::{
    Channel, ChannelId, ClientMsg, ErrorCode, KeyAction, MemberConfig, ShowConfig,
};
use connect_server::{StaticShowSource, TestNode};
use connect_testclient::{PLAYOUT_BUFFER, ProbeStream, TestClient};
use url::Url;

const TT: &str = "mb_tt";
const TT2: &str = "mb_tt2";
const C1: &str = "mb_c1";
const C2: &str = "mb_c2";
const TL: &str = "mb_tl";
const MAX_MISS: f64 = 0.10;
const MATCH_WINDOW: Duration = Duration::from_millis(250);

/// One test at a time: the latency and detection gates must not share the CPU.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn probe() -> SignalParams {
    SignalParams {
        period_ms: 500.0,
        ..SignalParams::default()
    }
}

/// The uplink loss gate's probe: a burst every 230 ms, so its 45 s window holds 195 bursts, and the
/// period is no divisor of the node jitter buffer's 0.5 s drain (a drain 0.5 s after an underrun at
/// chirp offset x lands at x + 40 ms in the burst two periods on, just past its chirp). Each run
/// lands the (seeded) loss on different bursts, as the probe's phase against the uplink packets
/// differs per run (the device starts the probe, the loss counts packets from connect), so the
/// count is a sample: with 60 bursts at 500 ms, 2.7% of 1000 simulated phases missed 7 or more, and
/// the drain that follows an underrun by 0.5 s fell on the next burst at the same place, so losses
/// cost bursts in pairs. See [`LOSS_MIN_HEARD`].
fn loss_probe() -> SignalParams {
    SignalParams {
        period_ms: 230.0,
        ..SignalParams::default()
    }
}

fn member(id: &str, assigns: Vec<connect_proto::Assign>) -> MemberConfig {
    common::member(id, id, assigns)
}

fn show() -> ShowConfig {
    let a = common::assign;
    ShowConfig {
        show: common::SHOW.into(),
        org: common::ORG.into(),
        name: "Core".into(),
        version: 1,
        channels: (1..=2)
            .map(|id| Channel {
                id,
                name: format!("Ch {id}"),
                color: "#336699".into(),
            })
            .collect(),
        members: vec![
            member(TT, vec![a(1, true, false)]),
            member(TT2, vec![a(2, true, false)]),
            member(C1, vec![a(1, true, true)]),
            member(C2, vec![a(2, false, true)]),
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

fn ws_url(ws: SocketAddr) -> Url {
    Url::parse(&format!("ws://{ws}/ws")).unwrap()
}

async fn client(ws: SocketAddr, m: &str) -> TestClient {
    TestClient::join(ws, &common::token(m))
        .await
        .unwrap_or_else(|e| panic!("{m} joins: {e:#}"))
}

/// A core client on a software device.
struct Core {
    session: Session,
    dev: SoftDevice,
    events: Receiver<SessionEvent>,
}

fn silence() -> Source {
    Box::new(|mic: &mut [f32]| mic.fill(0.0))
}

fn probe_source() -> Source {
    probe_source_with(probe())
}

fn probe_source_with(params: SignalParams) -> Source {
    let mut p = ProbeStream::new(params);
    Box::new(move |mic: &mut [f32]| p.fill(mic))
}

async fn try_core(
    ws: SocketAddr,
    token: String,
    jitter: JitterConfig,
    source: Source,
) -> Result<Core, (JoinError, SoftDevice)> {
    let (pipe, cap, ren) = AudioPipe::new(jitter);
    let dev = SoftDevice::start(cap, ren, 240, source);
    let (tx, events) = channel();
    let url = ws_url(ws);
    let opts = MediaOptions {
        jitter,
        ..MediaOptions::default()
    };
    let joined =
        tokio::task::spawn_blocking(move || Session::join(&url, &token, &[], &opts, pipe, tx))
            .await
            .unwrap();
    match joined {
        Ok(session) => Ok(Core {
            session,
            dev,
            events,
        }),
        Err((e, _pipe)) => Err((e, dev)),
    }
}

async fn core(ws: SocketAddr, m: &str, jitter: JitterConfig, source: Source) -> Core {
    match try_core(ws, common::token(m), jitter, source).await {
        Ok(c) => c,
        Err((e, _)) => panic!("{m} (core) joins: {e:?}"),
    }
}

impl Core {
    /// Leaves; the device's recording.
    async fn stop(self) -> SoftRecording {
        let Core { session, dev, .. } = self;
        tokio::task::spawn_blocking(move || {
            let _pipe = session.close();
            dev.stop()
        })
        .await
        .unwrap()
    }
}

/// When the device rendered sample `i` of its recording.
fn rendered_at(rec: &SoftRecording, i: f64) -> Instant {
    let n = rec.period_frames as f64;
    let k = (i / n).floor() as usize;
    let k = k.min(rec.callbacks.len() - 1);
    let off = i - k as f64 * n;
    host_instant(rec.callbacks[k]) + Duration::from_secs_f64(off / f64::from(RATE))
}

/// Index range of the recording's samples rendered in `[from, to)`.
fn range(rec: &SoftRecording, from: Instant, to: Instant) -> (usize, usize) {
    let n = rec.period_frames as usize;
    let lo = rec.callbacks.partition_point(|&ns| host_instant(ns) < from);
    let hi = rec.callbacks.partition_point(|&ns| host_instant(ns) < to);
    (lo * n, hi * n)
}

struct Heard {
    latency: Vec<Option<Duration>>,
    detections: usize,
    stray: usize,
    max_rms_dbfs: f64,
}

impl Heard {
    fn detected(&self) -> usize {
        self.latency.iter().filter(|l| l.is_some()).count()
    }
}

fn left(rec: &SoftRecording) -> Vec<f32> {
    rec.rendered.iter().step_by(2).copied().collect()
}

/// What the core's device rendered over `[from, to)`, matched against the talker's `emits`.
fn core_heard(rec: &SoftRecording, from: Instant, to: Instant, emits: &[Instant]) -> Heard {
    let l = left(rec);
    let (lo, hi) = range(rec, from, to);
    let window = &l[lo..hi.min(l.len())];
    let onsets = detect_onsets(window, &probe(), &DetectorConfig::default(), RATE);
    let at: Vec<Instant> = onsets
        .iter()
        .map(|s| rendered_at(rec, lo as f64 + s * f64::from(RATE)))
        .collect();
    let mut used = vec![false; at.len()];
    let latency = emits
        .iter()
        .map(|&e| {
            let hit = at
                .iter()
                .enumerate()
                .find(|&(i, &a)| !used[i] && a >= e && a.duration_since(e) < MATCH_WINDOW);
            hit.map(|(i, &a)| {
                used[i] = true;
                a.duration_since(e)
            })
        })
        .collect();
    Heard {
        latency,
        detections: onsets.len(),
        stray: used.iter().filter(|u| !**u).count(),
        max_rms_dbfs: max_rms_dbfs(window),
    }
}

fn max_rms_dbfs(x: &[f32]) -> f64 {
    let w = RATE as usize / 10;
    let m = x
        .chunks(w)
        .map(|c| (c.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / c.len() as f64).sqrt())
        .fold(0.0f64, f64::max);
    20.0 * m.max(1e-12).log10()
}

/// Plays `bursts` probe bursts from `talker` at `phase`, then stops; the onset capture times.
async fn talk(talker: &TestClient, bursts: usize, phase: Duration) -> Vec<Instant> {
    let p = probe();
    let planned = talker.start_probe_at_phase(p, phase);
    let burst = Duration::from_secs_f64(p.burst_ms / 1000.0);
    let last = planned[bursts - 1] + burst + Duration::from_millis(20);
    tokio::time::sleep_until(last.into()).await;
    talker.stop_probe();
    tokio::time::sleep(Duration::from_millis(150)).await;
    planned[..bursts].to_vec()
}

async fn key(c: &TestClient, channel: ChannelId, action: KeyAction) {
    c.send(ClientMsg::Key { channel, action }).await;
}

/// Detections of probe `p` in what the test client `l` received over `[from, to)`.
fn client_detections(l: &TestClient, from: Instant, to: Instant, p: &SignalParams) -> usize {
    let (samples, _) = l.received();
    let lo = l.index_at(from).min(samples.len());
    let hi = l.index_at(to).min(samples.len());
    detect_onsets(&samples[lo..hi], p, &DetectorConfig::default(), RATE).len()
}

fn report(what: &str, h: &Heard, bursts: usize) {
    let missed: Vec<usize> = (0..h.latency.len())
        .filter(|&i| h.latency[i].is_none())
        .collect();
    println!(
        "{what}: detected {}/{bursts} (missed {missed:?}, detections {}, stray {}), max RMS {:.1} dBFS",
        h.detected(),
        h.detections,
        h.stray,
        h.max_rms_dbfs
    );
}

/// Waits for the next session event within `t`.
async fn next_event(c: &Core, t: Duration) -> Option<SessionEvent> {
    let deadline = Instant::now() + t;
    loop {
        match c.events.try_recv() {
            Ok(e) => return Some(e),
            Err(_) if Instant::now() >= deadline => return None,
            Err(_) => tokio::time::sleep(Duration::from_millis(10)).await,
        }
    }
}

async fn wait_closed(c: &Core, t: Duration) -> Option<CloseReason> {
    let deadline = Instant::now() + t;
    while let Some(e) = next_event(c, deadline.saturating_duration_since(Instant::now())).await {
        if let SessionEvent::Closed(r) = e {
            return Some(r);
        }
    }
    None
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
        * 1000.0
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

fn percentile(ms: &[f64], q: f64) -> f64 {
    let rank = ((q * ms.len() as f64).ceil() as usize).clamp(1, ms.len());
    ms[rank - 1]
}

// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn core_hears_testclient_on_its_channel() {
    let _serial = SERIAL.lock().await;
    let node = node().await;
    let core = core(node.ws, C1, JitterConfig::DEFAULT, silence()).await;
    let tt = client(node.ws, TT).await;
    key(&tt, 1, KeyAction::Latch).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let from = Instant::now();
    const BURSTS: usize = 60; // 30 s at 500 ms
    let emits = talk(&tt, BURSTS, Duration::ZERO).await;
    let to = Instant::now();
    let rec = core.stop().await;
    let h = core_heard(&rec, from, to, &emits);
    report("core on 1 hears tt", &h, BURSTS);
    let missed = BURSTS - h.detected();
    assert!(
        missed as f64 <= MAX_MISS * BURSTS as f64,
        "core missed {missed}/{BURSTS}"
    );
    assert_eq!(h.stray, 0, "detections nobody sent");
}

#[tokio::test(flavor = "multi_thread")]
async fn core_isolated_from_other_channel() {
    let _serial = SERIAL.lock().await;
    let node = node().await;
    let core = core(node.ws, C2, JitterConfig::DEFAULT, silence()).await;
    let tt = client(node.ws, TT).await;
    let tt2 = client(node.ws, TT2).await;
    const BURSTS: usize = 12;

    key(&tt, 1, KeyAction::Latch).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let from = Instant::now();
    let on1 = talk(&tt, BURSTS, Duration::ZERO).await;
    let mid = Instant::now();
    key(&tt, 1, KeyAction::Unlatch).await;

    // Positive control: the talker on 2 is heard.
    key(&tt2, 2, KeyAction::Latch).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let from2 = Instant::now();
    let on2 = talk(&tt2, BURSTS, Duration::ZERO).await;
    let to = Instant::now();
    let rec = core.stop().await;

    let not = core_heard(&rec, from, mid, &on1);
    report("core on 2 while tt talks on 1", &not, BURSTS);
    let (lo, hi) = range(&rec, from, mid);
    assert!(
        hi - lo >= (0.9 * (mid - from).as_secs_f64() * f64::from(RATE)) as usize,
        "the device rendered the whole window"
    );
    assert_eq!(not.detections, 0, "core on 2 heard channel 1");
    assert!(
        not.max_rms_dbfs < -60.0,
        "core on 2 rendered {:.1} dBFS while channel 1 talked",
        not.max_rms_dbfs
    );

    let yes = core_heard(&rec, from2, to, &on2);
    report("core on 2 while tt2 talks on 2", &yes, BURSTS);
    assert!(
        (BURSTS - yes.detected()) as f64 <= MAX_MISS * BURSTS as f64,
        "positive control on 2 missed {}/{BURSTS}",
        BURSTS - yes.detected()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn core_sends_nothing_without_key() {
    let _serial = SERIAL.lock().await;
    let node = node().await;
    let tl = client(node.ws, TL).await;
    let core = core(node.ws, C1, JitterConfig::DEFAULT, probe_source()).await;
    // The core's own gate is off: nothing leaves. (No key on the node meanwhile: a keyed session
    // that sends nothing for 3 s is removed by the node's liveness rule.)
    core.session.set_tx(false);
    let before = node.stats.audio_packets.load(Ordering::Relaxed);
    let from = Instant::now();
    tokio::time::sleep(Duration::from_secs(5)).await;
    let silent = node.stats.audio_packets.load(Ordering::Relaxed) - before;
    let mid = Instant::now();
    assert_eq!(silent, 0, "audio packets from the core with tx off");
    assert_eq!(client_detections(&tl, from, mid, &probe()), 0);

    core.session.send(ClientMsg::Key {
        channel: 1,
        action: KeyAction::Latch,
    });
    core.session.set_tx(true);
    tokio::time::sleep(Duration::from_secs(5)).await;
    let to = Instant::now();
    let sent = node.stats.audio_packets.load(Ordering::Relaxed) - before;
    let heard = client_detections(&tl, mid, to, &probe());
    println!("tx off: {silent} packets; tx on: {sent} packets, {heard} bursts heard on 1");
    assert!(
        sent >= 400,
        "tx on sends every 10 ms ({sent} packets in 5 s)"
    );
    // 10 bursts in 5 s (the first may straddle the switch).
    assert!(heard >= 8, "tl heard {heard} bursts from the core");
    let _ = core.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn core_path_latency_within_budget() {
    let _serial = SERIAL.lock().await;
    let node = node().await;
    let core = core(node.ws, C1, JitterConfig::WIRED, silence()).await;
    let tt = client(node.ws, TT).await;
    key(&tt, 1, KeyAction::Down).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    const PHASES: usize = 10;
    const PER_PHASE: usize = 6;
    let from = Instant::now();
    let mut emits = Vec::new();
    for i in 0..PHASES {
        let phase = Duration::from_micros(500 + 1000 * i as u64);
        emits.extend(talk(&tt, PER_PHASE, phase).await);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    key(&tt, 1, KeyAction::Up).await;
    let to = Instant::now();
    let rec = core.stop().await;
    let h = core_heard(&rec, from, to, &emits);
    report("core path", &h, PHASES * PER_PHASE);

    let mut ms: Vec<f64> = h
        .latency
        .iter()
        .map(|l| l.map_or(f64::INFINITY, |d| d.as_secs_f64() * 1000.0))
        .collect();
    for (i, c) in ms.chunks(PER_PHASE).enumerate() {
        let v: Vec<String> = c.iter().map(|x| format!("{x:.1}")).collect();
        println!("  phase {i}.5 ms: {}", v.join(" "));
    }
    ms.sort_by(f64::total_cmp);
    let (p50, p95, max) = (
        percentile(&ms, 0.5),
        percentile(&ms, 0.95),
        ms[ms.len() - 1],
    );
    let budget = core_budget_ms();
    println!(
        "core path latency (WIRED jitter, 5 ms device): p50 {p50:.2} ms, p95 {p95:.2} ms, max {max:.2} ms, \
         n {} detected {} (budget p95 {budget} ms; test client playout buffer {PLAYOUT_BUFFER:?} not involved)",
        ms.len(),
        h.detected()
    );
    assert!(h.detected() >= 57, "detected {}/60", h.detected());
    assert!(
        p95 <= budget,
        "core path p95 {p95:.2} ms over {budget} ms (p50 {p50:.2})"
    );
}

/// Least share of the probe's bursts heard through 5% uplink loss (seeded, after encryption, as a
/// lossy network) in `uplink_loss_survives`. What the loss costs (2026-12-26 investigation): the
/// uplink Opus packets for the probe are CELT-only (TOC config 30 for 94% of frames), which carry
/// no in-band FEC, so the node's FEC decode of a lost frame is plain PLC (bit-identical); a
/// concealed 10 ms inside a 40 ms chirp fails the detector about one time in eight. And the node's
/// jitter buffer, at 0 extra frames, takes a loss as an underrun (concealed, one frame inserted)
/// and drains a frame 0.5 s later. Through the real node code with ideal arrival over 195 bursts
/// (1000 simulated probe phases): mean 7.8 misses (4.0%), standard deviation 3.0, most 21. The
/// Windows box misses about 1.5 more. The bar allows 25 (at least 170 of 195): no simulated phase
/// fails it, even with every count raised by 2. Expected false failures: below 0.1% per run (none
/// in 1000 phases; an estimate, not a measured CI rate).
const LOSS_MIN_HEARD: f64 = 0.87;

#[tokio::test(flavor = "multi_thread")]
async fn uplink_loss_survives() {
    let _serial = SERIAL.lock().await;
    let node = node().await;
    let tl = client(node.ws, TL).await;
    let p = loss_probe();
    let core = core(node.ws, C1, JitterConfig::DEFAULT, probe_source_with(p)).await;
    core.session.set_test_uplink_loss(0.05);
    core.session.send(ClientMsg::Key {
        channel: 1,
        action: KeyAction::Latch,
    });
    core.session.set_tx(true);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let from = Instant::now();
    let window = Duration::from_secs(45);
    tokio::time::sleep(window).await;
    let to = Instant::now();
    // 195 bursts lie wholly inside the window (a 196th may, at its edges).
    let bursts = (window.as_secs_f64() * 1000.0 / p.period_ms).floor();
    let (sent, dropped) = core.session.test_uplink_counts();
    let heard = client_detections(&tl, from, to, &p);
    println!("5% uplink loss: {dropped} of {sent} packets dropped; {heard}/{bursts} bursts heard");
    assert!(dropped > 0 && (dropped as f64) < 0.1 * sent as f64);
    // At least 170 of 195 (a 90% bar on 60 bursts at 500 ms failed 2.7% of simulated phases with
    // ideal arrival, more on Windows runners).
    assert!(
        heard as f64 >= LOSS_MIN_HEARD * bursts,
        "heard {heard}/{bursts} bursts through 5% loss"
    );
    let _ = core.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn node_clock_offset_is_small_on_loopback() {
    let _serial = SERIAL.lock().await;
    let node = node().await;
    let core = core(node.ws, C1, JitterConfig::DEFAULT, silence()).await;
    let deadline = Instant::now() + Duration::from_secs(10);
    while core.session.node_clock().pongs() < 3 {
        assert!(Instant::now() < deadline, "3 pongs within 10 s");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let clock = core.session.node_clock();
    let ours = clock.to_node_ms(Instant::now()).expect("offset known");
    let node_now = now_ms();
    let rtt = clock.rtt_ms().expect("rtt known");
    println!(
        "node clock: offset error {:.3} ms, rtt {rtt:.3} ms",
        ours - node_now
    );
    assert!((ours - node_now).abs() < 2.0, "{ours} vs {node_now}");
    assert!((0.0..50.0).contains(&rtt));
    let _ = core.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn socket_reader_has_no_timeout() {
    let _serial = SERIAL.lock().await;
    let node = node().await;
    let core = core(node.ws, C1, JitterConfig::DEFAULT, silence()).await;
    assert_eq!(core.session.socket_read_timeout().unwrap(), None);
    let _ = core.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn close_reasons_and_pipe_returned() {
    let _serial = SERIAL.lock().await;

    // Node shutdown: the WebSocket closes.
    let node1 = node().await;
    let core1 = core(node1.ws, C1, JitterConfig::DEFAULT, silence()).await;
    node1.shutdown();
    assert_eq!(
        wait_closed(&core1, Duration::from_secs(5)).await,
        Some(CloseReason::WsClosed)
    );
    let _ = core1.stop().await;

    // Downlink gone for 3 s: media lost (and not before).
    let node = node().await;
    let core2 = core(node.ws, C1, JitterConfig::DEFAULT, silence()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let t0 = Instant::now();
    core2.session.set_test_drop_downlink(true);
    let r = wait_closed(&core2, Duration::from_secs(6)).await;
    let after = t0.elapsed();
    println!("media lost after {after:?}");
    assert_eq!(r, Some(CloseReason::MediaLost));
    assert!(after >= Duration::from_millis(2_900), "{after:?}");
    let _ = core2.stop().await;

    // Bad token: refused, the pipe comes back and joins again.
    let (pipe, cap, ren) = AudioPipe::new(JitterConfig::DEFAULT);
    let dev = SoftDevice::start(cap, ren, 240, silence());
    let url = ws_url(node.ws);
    let (tx, _rx) = channel();
    let opts = MediaOptions::default();
    let (url2, opts2) = (url.clone(), opts.clone());
    let refused = tokio::task::spawn_blocking(move || {
        Session::join(&url, "not-a-token", &[], &opts, pipe, tx)
    })
    .await
    .unwrap();
    let pipe = match refused {
        Err((JoinError::Refused(ErrorCode::BadToken), pipe)) => pipe,
        Err((e, _)) => panic!("refused with {e:?}"),
        Ok(_) => panic!("a bad token joined"),
    };
    let token = common::token(C1);
    let (tx, _rx) = channel();
    let s =
        tokio::task::spawn_blocking(move || Session::join(&url2, &token, &[], &opts2, pipe, tx))
            .await
            .unwrap()
            .map_err(|(e, _)| e)
            .expect("the returned pipe joins");
    // close() hands the pipe back.
    let pipe: AudioPipe = tokio::task::spawn_blocking(move || s.close())
        .await
        .unwrap();
    assert_eq!(pipe.stats().faults, 0);
    let _ = dev.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn no_closed_event_before_join_returns() {
    let _serial = SERIAL.lock().await;
    let node = node().await;
    // Media blocked, so the join waits in its connect window; the node goes away meanwhile.
    let (pipe, _cap, _ren) = AudioPipe::new(JitterConfig::DEFAULT);
    let (tx, events) = channel();
    let url = ws_url(node.ws);
    let token = common::token(C1);
    let opts = MediaOptions {
        connect_window: Duration::from_secs(4),
        test: TestNet::BlockAll,
        ..MediaOptions::default()
    };
    let join =
        tokio::task::spawn_blocking(move || Session::join(&url, &token, &[], &opts, pipe, tx));
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    node.shutdown();
    let r = join.await.unwrap();
    match r {
        Err((e, _pipe)) => println!("join failed as it should: {e:?}"),
        Ok(_) => panic!("joined with media blocked"),
    }
    while let Ok(e) = events.try_recv() {
        assert!(
            !matches!(e, SessionEvent::Closed(_)),
            "a Closed event for a join that never returned Ok"
        );
    }
}

/// A listen-only member that never keys stays up (ICE consent keeps the node's session; the
/// node's 3 s silence rule applies only while keyed) and keeps hearing downlink.
#[tokio::test(flavor = "multi_thread")]
async fn listen_only_session_stays_up() {
    let _serial = SERIAL.lock().await;
    let node = node().await;
    let core = core(node.ws, C2, JitterConfig::DEFAULT, silence()).await;
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(62) {
        if let Some(SessionEvent::Closed(r)) = next_event(&core, Duration::from_millis(500)).await {
            panic!("listen-only session closed after {:?}: {r:?}", t0.elapsed());
        }
    }
    let rec = core.stop().await;
    // Still receiving at the end: the node's mix (silence, decoded) kept the ring fed.
    println!(
        "listen-only 62 s: {} callbacks, no close",
        rec.callbacks.len()
    );
    assert!(rec.callbacks.len() > 10_000);
}
