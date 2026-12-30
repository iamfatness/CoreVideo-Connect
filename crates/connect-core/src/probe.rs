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

use serde::{Deserialize, Serialize};

use crate::net::clock::NodeClock;

/// A heard burst counts for an emission within this long after it.
pub const PAIR_WINDOW_MS: f64 = 1000.0;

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
    let _ = (capture_host_ns, input_ns, clock);
    todo!("Task 12")
}

/// Node-clock ms of a detection: its render host time (ms) plus the output latency.
pub fn heard_node_ms(render_host_ms: f64, output_ns: u32, clock: &NodeClock) -> Option<f64> {
    let _ = (render_host_ms, output_ns, clock);
    todo!("Task 12")
}

/// Each burst `talker` emitted matched with the first burst `listener` heard in
/// `[E, E + 1000 ms)`; the rest are missed. Percentiles are nearest-rank, over the matched.
pub fn pair(talker: &ProbeReport, listener: &ProbeReport) -> PairStats {
    let _ = (talker, listener, PAIR_WINDOW_MS);
    todo!("Task 12")
}

/// The report as JSON (what Share JSON and `connect-probe run --out` write).
#[uniffi::export]
pub fn probe_report_json(report: ProbeReport) -> String {
    let _ = report;
    todo!("Task 12")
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
