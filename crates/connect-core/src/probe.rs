//! The on-device latency probe (plan Task 12, decision 17's model, named as a model as the spike
//! was): probe mode swaps the mic for the chirp probe and records the device's own output; the
//! probe thread (`cc-probe`, normal priority, never a real-time or IO thread) detects the bursts
//! heard and maps both ends to the node's clock.
//!
//! - **Emitted** = capture host time of a burst's first sample − the device-reported input latency.
//! - **Heard** = render host time of a detected burst's first sample + the device-reported output
//!   latency.
//!
//! Both through [`NodeClock`] (the offset of the minimum-RTT pong of the last 10 s), so two probes
//! on two devices share one clock: [`pair`] matches each burst a talker emitted with the first one
//! the listener heard in `[E, E + 1000 ms)`. The latencies are the device-reported ones, not
//! acoustic; `connect-probe` (no device I/O) is the far end on the owner's wired Mac.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use chirp::{DetectorConfig, SignalParams, detect_onsets};
use serde::{Deserialize, Serialize};

use crate::audio::{ProbeSwitch, ProbeTap, RATE};
use crate::net::clock::NodeClock;

/// A heard burst counts for an emission within this long after it.
pub const PAIR_WINDOW_MS: f64 = 1000.0;
/// The probe thread wakes this often.
const POLL: Duration = Duration::from_millis(50);
/// Detection window (two probe periods) and the overlap kept for the next one (a burst starting
/// in the overlap is detected whole in the next window).
const WINDOW: usize = 4 * RATE as usize;
const KEEP: usize = RATE as usize;

/// One probe run's numbers (JSON as `connect-probe` writes it; `pair` reads two of them).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct ProbeReport {
    /// Node-clock ms of every burst this device emitted (capture host time − input latency).
    pub emitted_node_ms: Vec<f64>,
    /// Node-clock ms of every burst this device heard (render host time + output latency).
    pub heard_node_ms: Vec<f64>,
    /// Median round trip of the node's pongs during the run (0 without a pong).
    pub rtt_ms_p50: f64,
    pub input_latency_ms: f64,
    pub output_latency_ms: f64,
    pub io_buffer_ms: f64,
    /// `headset`, `speaker` or `bluetooth`.
    pub route: String,
    /// `wired`, `wifi`, `cellular` or `other`.
    pub network: String,
    /// `direct`, `relay-udp`, `relay-tcp`, `relay-tls` (empty before media flowed).
    pub media_path: String,
    pub jitter_target_ms_p95: f64,
    /// Render underruns during the run.
    pub underruns: u64,
    /// How long the run recorded.
    pub seconds: f64,
}

/// One direction: talker's emissions against the listener's detections.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PairStats {
    /// Emissions heard within the window.
    pub n: u32,
    /// Emissions with no burst heard within the window.
    pub missed: u32,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub max_ms: f64,
}

/// Node-clock ms of an emission: its capture host time (ns) less the input latency.
pub fn emitted_node_ms(capture_host_ns: u64, input_ns: u32, clock: &NodeClock) -> Option<f64> {
    clock.host_ms_to_node_ms(capture_host_ns as f64 / 1e6 - f64::from(input_ns) / 1e6)
}

/// Node-clock ms of a detection: its render host time (ms) plus the output latency.
pub fn heard_node_ms(render_host_ms: f64, output_ns: u32, clock: &NodeClock) -> Option<f64> {
    clock.host_ms_to_node_ms(render_host_ms + f64::from(output_ns) / 1e6)
}

/// Nearest-rank percentile of sorted values (0 when empty).
fn percentile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = ((q * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    sorted[rank - 1]
}

fn sorted(v: &[f64]) -> Vec<f64> {
    let mut s: Vec<f64> = v.iter().copied().filter(|x| x.is_finite()).collect();
    s.sort_by(f64::total_cmp);
    s
}

/// Each burst `talker` emitted matched with the first burst `listener` heard in
/// `[E, E + 1000 ms)`; the rest are missed. Percentiles are nearest-rank, over the matched.
pub fn pair(talker: &ProbeReport, listener: &ProbeReport) -> PairStats {
    let heard = sorted(&listener.heard_node_ms);
    let mut lat = Vec::new();
    let mut missed = 0u32;
    for &e in &sorted(&talker.emitted_node_ms) {
        let i = heard.partition_point(|&h| h < e);
        match heard.get(i) {
            Some(&h) if h < e + PAIR_WINDOW_MS => lat.push(h - e),
            _ => missed += 1,
        }
    }
    lat.sort_by(f64::total_cmp);
    PairStats {
        n: lat.len() as u32,
        missed,
        p50_ms: percentile(&lat, 0.5),
        p95_ms: percentile(&lat, 0.95),
        max_ms: lat.last().copied().unwrap_or(0.0),
    }
}

/// The report as JSON (what Share JSON and `connect-probe run --out` write).
#[uniffi::export]
pub fn probe_report_json(report: ProbeReport) -> String {
    serde_json::to_string_pretty(&report).unwrap_or_default()
}

/// What the client tells a running probe (its task updates it while live).
#[derive(Clone, Debug, Default)]
pub(crate) struct ProbeFeed {
    pub(crate) clock: Option<NodeClock>,
    pub(crate) route: String,
    pub(crate) network: String,
    pub(crate) media_path: String,
}

/// Finds the bursts in the recorded output and their render host times.
struct Detector {
    buf: Vec<f32>,
    /// Absolute sample index of `buf[0]`.
    start: u64,
    /// Absolute sample index after the last sample recorded.
    total: u64,
    /// (absolute index, host ns) of each recorded callback's first sample.
    marks: VecDeque<(u64, u64)>,
    /// Absolute index of the last burst taken (a burst is taken once).
    last: Option<f64>,
    params: SignalParams,
    cfg: DetectorConfig,
}

impl Detector {
    fn new() -> Detector {
        Detector {
            buf: Vec::with_capacity(WINDOW + RATE as usize),
            start: 0,
            total: 0,
            marks: VecDeque::new(),
            last: None,
            params: SignalParams::default(),
            cfg: DetectorConfig::default(),
        }
    }

    fn drain(&mut self, tap: &mut ProbeTap) {
        while let Some(m) = tap.pop_block(&mut self.buf) {
            self.marks.push_back((self.total, m.host_ns));
            self.total += u64::from(m.frames);
        }
    }

    /// Host time (ms) of absolute sample `at`.
    fn host_ms(&self, at: f64) -> Option<f64> {
        let &(idx, ns) = self.marks.iter().rev().find(|(i, _)| (*i as f64) <= at)?;
        Some(ns as f64 / 1e6 + (at - idx as f64) * 1000.0 / f64::from(RATE))
    }

    /// Detects in every full window (or, when `last_pass`, in everything left); the render host
    /// time (ms) of each burst found.
    fn detect(&mut self, last_pass: bool) -> Vec<f64> {
        let mut out = Vec::new();
        let half_period = self.params.period_ms * f64::from(RATE) / 2000.0;
        loop {
            let (len, cut) = if self.buf.len() >= WINDOW {
                (WINDOW, WINDOW - KEEP)
            } else if last_pass && !self.buf.is_empty() {
                (self.buf.len(), self.buf.len())
            } else {
                break;
            };
            for s in detect_onsets(&self.buf[..len], &self.params, &self.cfg, RATE) {
                let lag = s * f64::from(RATE);
                if lag >= cut as f64 {
                    continue;
                }
                let at = self.start as f64 + lag;
                if self.last.is_some_and(|l| at < l + half_period) {
                    continue;
                }
                self.last = Some(at);
                if let Some(ms) = self.host_ms(at) {
                    out.push(ms);
                }
            }
            self.buf.drain(..cut);
            self.start += cut as u64;
            while self.marks.len() >= 2 && self.marks[1].0 <= self.start {
                self.marks.pop_front();
            }
        }
        out
    }
}

/// A probe's accumulators.
#[derive(Default)]
struct Acc {
    emits_host_ns: Vec<u64>,
    heard_host_ms: Vec<f64>,
    emitted: Vec<f64>,
    heard: Vec<f64>,
    rtts: Vec<f64>,
    jitter: Vec<f64>,
    pongs: u64,
}

impl Acc {
    /// Maps what waits for a clock (everything, once one pong is in).
    fn map(&mut self, tap: &ProbeTap, clock: Option<&NodeClock>) {
        let Some(c) = clock else { return };
        if c.rtt_ms().is_none() {
            return;
        }
        let lat = tap.latency();
        for ns in self.emits_host_ns.drain(..) {
            if let Some(v) = emitted_node_ms(ns, lat.input_ns, c) {
                self.emitted.push(v);
            }
        }
        for ms in self.heard_host_ms.drain(..) {
            if let Some(v) = heard_node_ms(ms, lat.output_ns, c) {
                self.heard.push(v);
            }
        }
    }
}

/// A running probe: the `cc-probe` thread holding the tap.
pub(crate) struct ProbeRun {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<(Option<ProbeTap>, Option<ProbeReport>)>>,
    pub(crate) feed: Arc<Mutex<ProbeFeed>>,
    /// The probe generation this run armed.
    pub(crate) generation: u32,
}

impl ProbeRun {
    /// Probe mode on (the capture is the probe from the device's next callback) and the probe
    /// thread started.
    pub(crate) fn start(mut tap: ProbeTap, feed: ProbeFeed) -> ProbeRun {
        tap.clear();
        let switch = tap.switch();
        let generation = switch.arm();
        let stop = Arc::new(AtomicBool::new(false));
        let feed = Arc::new(Mutex::new(feed));
        let (s, f) = (stop.clone(), feed.clone());
        let thread = std::thread::Builder::new()
            .name("cc-probe".into())
            .spawn(move || run(tap, switch, &s, &f))
            .expect("spawn cc-probe");
        ProbeRun {
            stop,
            thread: Some(thread),
            feed,
            generation,
        }
    }

    /// Stops recording, detects what is left and gives back the tap and the report (None when the
    /// probe thread failed).
    pub(crate) fn finish(mut self) -> (Option<ProbeTap>, Option<ProbeReport>) {
        self.halt()
    }

    fn halt(&mut self) -> (Option<ProbeTap>, Option<ProbeReport>) {
        self.stop.store(true, Ordering::Release);
        match self.thread.take() {
            Some(t) => {
                t.thread().unpark();
                t.join().unwrap_or((None, None))
            }
            None => (None, None),
        }
    }
}

impl Drop for ProbeRun {
    fn drop(&mut self) {
        let _ = self.halt();
    }
}

fn run(
    mut tap: ProbeTap,
    switch: ProbeSwitch,
    stop: &AtomicBool,
    feed: &Mutex<ProbeFeed>,
) -> (Option<ProbeTap>, Option<ProbeReport>) {
    let began = Instant::now();
    let underruns0 = tap.render_underruns();
    let mut det = Detector::new();
    let mut acc = Acc::default();
    let ok = catch_unwind(AssertUnwindSafe(|| {
        loop {
            let last_pass = stop.load(Ordering::Acquire);
            if last_pass {
                switch.stop_recording();
            }
            while let Some(ns) = tap.pop_emit() {
                acc.emits_host_ns.push(ns);
            }
            det.drain(&mut tap);
            acc.heard_host_ms.extend(det.detect(last_pass));
            let j = tap.jitter_target_ms();
            if j > 0 {
                acc.jitter.push(f64::from(j));
            }
            let f = feed.lock().unwrap_or_else(PoisonError::into_inner).clone();
            if let Some(c) = &f.clock
                && c.pongs() > acc.pongs
            {
                acc.pongs = c.pongs();
                if let Some(r) = c.last_rtt_ms() {
                    acc.rtts.push(r);
                }
            }
            acc.map(&tap, f.clock.as_ref());
            if last_pass {
                return f;
            }
            std::thread::park_timeout(POLL);
        }
    }));
    let Ok(f) = ok else {
        switch.stop_recording();
        return (None, None);
    };
    let lat = tap.latency();
    acc.rtts.sort_by(f64::total_cmp);
    acc.jitter.sort_by(f64::total_cmp);
    let report = ProbeReport {
        emitted_node_ms: acc.emitted,
        heard_node_ms: acc.heard,
        rtt_ms_p50: percentile(&acc.rtts, 0.5),
        input_latency_ms: f64::from(lat.input_ns) / 1e6,
        output_latency_ms: f64::from(lat.output_ns) / 1e6,
        io_buffer_ms: f64::from(lat.io_buffer_ns) / 1e6,
        route: f.route,
        network: f.network,
        media_path: f.media_path,
        jitter_target_ms_p95: percentile(&acc.jitter, 0.95),
        underruns: tap.render_underruns().saturating_sub(underruns0),
        seconds: began.elapsed().as_secs_f64(),
    };
    (Some(tap), Some(report))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(emitted: &[f64], heard: &[f64]) -> ProbeReport {
        ProbeReport {
            emitted_node_ms: emitted.to_vec(),
            heard_node_ms: heard.to_vec(),
            rtt_ms_p50: 0.0,
            input_latency_ms: 0.0,
            output_latency_ms: 0.0,
            io_buffer_ms: 0.0,
            route: String::new(),
            network: String::new(),
            media_path: String::new(),
            jitter_target_ms_p95: 0.0,
            underruns: 0,
            seconds: 0.0,
        }
    }

    #[test]
    fn pair_matches_first_heard_in_window() {
        let talker = report(&[1000.0, 3000.0, 5000.0], &[]);
        // 900 is before the first emission; 1900 is a second burst in its window (not the first);
        // out of order on purpose.
        let listener = report(&[], &[3055.0, 1900.0, 1040.0, 900.0, 5030.0]);
        let s = pair(&talker, &listener);
        assert_eq!(s.n, 3);
        assert_eq!(s.missed, 0);
        // Latencies 40, 55, 30.
        assert_eq!(s.p50_ms, 40.0);
        assert_eq!(s.p95_ms, 55.0);
        assert_eq!(s.max_ms, 55.0);
    }

    #[test]
    fn pair_counts_missed() {
        let talker = report(&[1000.0, 3000.0, 5000.0, 7000.0], &[]);
        // 4000 is exactly E + 1000 for 3000 (outside the half-open window) and before 5000;
        // 7999 is inside 7000's.
        let listener = report(&[], &[1040.0, 4000.0, 7999.0]);
        let s = pair(&talker, &listener);
        assert_eq!(s.n, 2);
        assert_eq!(s.missed, 2);
        assert_eq!(s.max_ms, 999.0);
        // Nothing heard at all: every emission missed, zeros.
        let none = pair(&talker, &report(&[], &[]));
        assert_eq!((none.n, none.missed, none.p95_ms), (0, 4, 0.0));
    }

    #[test]
    fn node_clock_mapping_subtracts_input_latency_adds_output_latency() {
        let mut c = NodeClock::new();
        assert_eq!(emitted_node_ms(5_000_000_000, 0, &c), None);
        // Symmetric 2 ms round trip, node 1000 ms ahead of the host clock.
        c.on_pong(0.0, 1_001.0, 2.0);
        // Captured at host 5000 ms with 3 ms input latency: in the air at 4997, node 5997.
        assert_eq!(emitted_node_ms(5_000_000_000, 3_000_000, &c), Some(5_997.0));
        // Rendered at host 6000 ms with 4 ms output latency: out at 6004, node 7004.
        assert_eq!(heard_node_ms(6_000.0, 4_000_000, &c), Some(7_004.0));
        // No latency reported: the host times themselves.
        assert_eq!(emitted_node_ms(5_000_000_000, 0, &c), Some(6_000.0));
        assert_eq!(heard_node_ms(6_000.0, 0, &c), Some(7_000.0));
    }

    #[test]
    fn report_json_round_trips() {
        let r = report(&[1.5, 2.5], &[3.0]);
        let back: ProbeReport = serde_json::from_str(&probe_report_json(r.clone())).unwrap();
        assert_eq!(back, r);
    }
}
