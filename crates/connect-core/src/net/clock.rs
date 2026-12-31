//! The node's clock as seen from this device (plan decision 17): every `Pong` gives an offset
//! estimate `server_t - (t_sent + t_recv) / 2`; the estimate kept is the one from the
//! minimum-RTT pong of the last 10 s (pings go every 2 s), the least disturbed by queueing.
//! Client times are [`crate::audio::host_ns`] in ms; node times are the node's wall clock in ms.

use std::collections::VecDeque;
use std::time::Instant;

use crate::audio::host_ns;

/// Pongs older than this (by receive time) are forgotten.
const WINDOW_MS: f64 = 10_000.0;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Sample {
    recv_ms: f64,
    rtt_ms: f64,
    offset_ms: f64,
}

#[derive(Clone, Debug, Default)]
pub struct NodeClock {
    samples: VecDeque<Sample>,
    pongs: u64,
}

/// A host-clock instant in ms (the clock pings carry).
pub fn host_ms(t: Instant) -> f64 {
    host_ns(t) as f64 / 1e6
}

impl NodeClock {
    pub fn new() -> Self {
        Self::default()
    }

    /// One pong: the ping's send time `t_sent_ms` (host ms, echoed by the node), the node's
    /// `server_t` and the receive time `t_recv_ms` (host ms).
    pub fn on_pong(&mut self, t_sent_ms: f64, server_t: f64, t_recv_ms: f64) {
        let rtt_ms = t_recv_ms - t_sent_ms;
        if !(rtt_ms.is_finite() && server_t.is_finite()) || rtt_ms < 0.0 {
            return;
        }
        self.pongs += 1;
        self.samples.push_back(Sample {
            recv_ms: t_recv_ms,
            rtt_ms,
            offset_ms: server_t - (t_sent_ms + t_recv_ms) / 2.0,
        });
        while self
            .samples
            .front()
            .is_some_and(|s| s.recv_ms < t_recv_ms - WINDOW_MS)
        {
            self.samples.pop_front();
        }
    }

    fn best(&self) -> Option<&Sample> {
        self.samples
            .iter()
            .min_by(|a, b| a.rtt_ms.total_cmp(&b.rtt_ms))
    }

    /// The node's clock (ms) at host instant `host`; None before the first pong.
    pub fn to_node_ms(&self, host: Instant) -> Option<f64> {
        self.best().map(|s| host_ms(host) + s.offset_ms)
    }

    /// The node's clock (ms) at host time `host_ms` (a [`crate::audio::host_ns`] value in ms:
    /// a device callback's time); None before the first pong.
    pub fn host_ms_to_node_ms(&self, host_ms: f64) -> Option<f64> {
        self.best().map(|s| host_ms + s.offset_ms)
    }

    /// Round trip of the minimum-RTT pong of the last 10 s.
    pub fn rtt_ms(&self) -> Option<f64> {
        self.best().map(|s| s.rtt_ms)
    }

    /// Round trip of the latest pong.
    pub fn last_rtt_ms(&self) -> Option<f64> {
        self.samples.back().map(|s| s.rtt_ms)
    }

    /// Pongs taken since the session started.
    pub fn pongs(&self) -> u64 {
        self.pongs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_minimum_rtt_pong_of_the_window() {
        let mut c = NodeClock::new();
        assert_eq!(c.rtt_ms(), None);
        // True offset 1000 ms; the 2 ms round trip is the cleanest.
        c.on_pong(0.0, 1_000.0 + 3.0, 10.0); // rtt 10, symmetric-ish: offset 998
        c.on_pong(2_000.0, 1_000.0 + 2_001.0, 2_002.0); // rtt 2: offset 1000
        c.on_pong(4_000.0, 1_000.0 + 4_008.0, 4_010.0); // rtt 10: offset 1003
        assert_eq!(c.rtt_ms(), Some(2.0));
        assert_eq!(c.pongs(), 3);
        let s = c.best().unwrap();
        assert_eq!(s.offset_ms, 1_000.0);
        // 10 s later the clean pong has aged out.
        c.on_pong(12_500.0, 1_000.0 + 12_504.0, 12_506.0);
        assert_eq!(c.rtt_ms(), Some(6.0));
        // A negative round trip is ignored.
        c.on_pong(20_000.0, 0.0, 19_000.0);
        assert_eq!(c.pongs(), 4);
    }
}
