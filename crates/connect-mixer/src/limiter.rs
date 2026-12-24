//! Per-listener output limiter: ceiling -1 dBFS, instant attack, 50 ms exponential release.

use crate::{FRAME, RATE};

/// -1 dBFS.
pub const CEILING: f32 = 0.891;
/// Release time constant, seconds.
pub const RELEASE_S: f32 = 0.050;

/// Per-sample and per-frame release coefficients.
#[derive(Clone, Copy)]
pub(crate) struct Release {
    sample: f32,
    frame: f32,
}

impl Release {
    pub fn new() -> Release {
        let sample = (-1.0 / (RELEASE_S * RATE as f32)).exp();
        Release {
            sample,
            frame: sample.powi(FRAME as i32),
        }
    }
}

/// Linked stereo gain, carried from tick to tick.
#[derive(Clone, Copy)]
pub(crate) struct Limiter {
    gain: f32,
}

impl Limiter {
    pub fn new() -> Limiter {
        Limiter { gain: 1.0 }
    }

    /// Limits an interleaved stereo frame in place. `silent` frames (nothing routed) are all zero and
    /// only advance the release.
    pub fn process(&mut self, buf: &mut [f32; 2 * FRAME], silent: bool, r: Release) {
        if silent {
            self.gain = settle(1.0 - (1.0 - self.gain) * r.frame);
            return;
        }
        let mut g = self.gain;
        for pair in buf.as_chunks_mut::<2>().0 {
            let l = if pair[0].is_finite() { pair[0] } else { 0.0 };
            let rt = if pair[1].is_finite() { pair[1] } else { 0.0 };
            let peak = l.abs().max(rt.abs());
            let target = if peak > CEILING { CEILING / peak } else { 1.0 };
            g = if target < g {
                target
            } else {
                settle(target - (target - g) * r.sample)
            };
            pair[0] = (l * g).clamp(-CEILING, CEILING);
            pair[1] = (rt * g).clamp(-CEILING, CEILING);
        }
        self.gain = g;
    }
}

/// Snaps a gain within 1e-6 of unity to exactly unity, so an unlimited signal passes bit-exact.
fn settle(g: f32) -> f32 {
    if 1.0 - g < 1e-6 { 1.0 } else { g }
}
