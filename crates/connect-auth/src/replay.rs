//! Single use per node: every accepted `jti` is held until its token can no longer verify.
//!
//! A token verifies while `exp > now - SKEW_S`, so its `jti` is held until wall-clock
//! `exp + SKEW_S`. A wall clock can step (NTP, a VM resume), so an entry is also held for that
//! same span on the monotonic clock from the moment it was accepted, and is dropped only when
//! both clocks say it is past. A wall clock stepping back can therefore never revive a used token,
//! and stepping forward cannot purge one early. Only fully verified tokens are entered, so the set
//! grows only with genuinely signed joins inside one 180 s window.

use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Debug)]
struct Held {
    /// Wall-clock second from which the token can no longer verify.
    until_s: u64,
    /// Monotonic instant at or after which the same holds.
    until_mono: Instant,
}

#[derive(Debug, Default)]
pub(crate) struct ReplaySet {
    seen: HashMap<String, Held>,
}

impl ReplaySet {
    /// Drops entries past on both clocks.
    pub(crate) fn purge(&mut self, now_s: u64, mono: Instant) {
        self.seen
            .retain(|_, h| !(now_s >= h.until_s && mono >= h.until_mono));
    }

    pub(crate) fn contains(&self, jti: &str) -> bool {
        self.seen.contains_key(jti)
    }

    /// Records `jti` as used, held until wall-clock `until_s` (and the same span of monotonic
    /// time from `mono`).
    pub(crate) fn insert(&mut self, jti: String, until_s: u64, now_s: u64, mono: Instant) {
        let span = Duration::from_secs(until_s.saturating_sub(now_s));
        let until_mono = mono.checked_add(span).unwrap_or(mono);
        self.seen.insert(
            jti,
            Held {
                until_s,
                until_mono,
            },
        );
    }

    pub(crate) fn len(&self) -> usize {
        self.seen.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_until_both_clocks_pass() {
        let t0 = Instant::now();
        let mut r = ReplaySet::default();
        r.insert("a".into(), 200, 100, t0);
        // Wall clock past, monotonic not: held.
        r.purge(500, t0 + Duration::from_secs(10));
        assert!(r.contains("a"));
        // Monotonic past, wall clock stepped back: held.
        r.purge(150, t0 + Duration::from_secs(500));
        assert!(r.contains("a"));
        // Both past: dropped.
        r.purge(200, t0 + Duration::from_secs(100));
        assert!(!r.contains("a"));
        assert_eq!(r.len(), 0);
    }
}
