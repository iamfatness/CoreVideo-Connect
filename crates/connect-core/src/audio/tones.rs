//! The panel's key tones, as the web panel plays them, mixed into the playout before the ear
//! fold (so they follow the Comms ear):
//!
//! - Ring (`web/src/ui/ring.ts`): 1046.5 Hz at 0 s and 1318.5 Hz at 0.18 s, 0.14 s each, peak
//!   0.18, 10 ms linear ramps, every 2 s while ringing.
//! - Call signal (`web/src/ui/signal.ts`): three 1760 Hz beeps of 0.07 s with 0.06 s gaps, peak
//!   0.16, 8 ms linear ramps, once per signal.

use std::f64::consts::TAU;

use super::RATE;

const fn samples(ms: u64) -> u64 {
    ms * RATE as u64 / 1000
}

struct Tone {
    hz: f64,
    start: u64,
    len: u64,
    ramp: u64,
    level: f64,
}

impl Tone {
    /// The tone's sample at `pos` (from the pattern's start), 0 outside it.
    fn at(&self, pos: u64) -> f32 {
        if pos < self.start || pos >= self.start + self.len {
            return 0.0;
        }
        let n = pos - self.start;
        let env = if n < self.ramp {
            n as f64 / self.ramp as f64
        } else if n > self.len - self.ramp {
            (self.len - n) as f64 / self.ramp as f64
        } else {
            1.0
        };
        (self.level * env * (TAU * self.hz * n as f64 / f64::from(RATE)).sin()) as f32
    }
}

const RING: [Tone; 2] = [
    Tone {
        hz: 1046.5,
        start: 0,
        len: samples(140),
        ramp: samples(10),
        level: 0.18,
    },
    Tone {
        hz: 1318.5,
        start: samples(180),
        len: samples(140),
        ramp: samples(10),
        level: 0.18,
    },
];
const RING_PERIOD: u64 = samples(2_000);
/// The end of a ring burst (a ring turned off stops here).
const RING_END: u64 = samples(320);

const SIGNAL: [Tone; 3] = [
    Tone {
        hz: 1760.0,
        start: 0,
        len: samples(70),
        ramp: samples(8),
        level: 0.16,
    },
    Tone {
        hz: 1760.0,
        start: samples(130),
        len: samples(70),
        ramp: samples(8),
        level: 0.16,
    },
    Tone {
        hz: 1760.0,
        start: samples(260),
        len: samples(70),
        ramp: samples(8),
        level: 0.16,
    },
];
const SIGNAL_END: u64 = samples(330);

#[derive(Default)]
pub struct Tones {
    ringing: bool,
    /// Position in the ring's 2 s cycle; None = silent.
    ring_pos: Option<u64>,
    signal_pos: Option<u64>,
}

impl Tones {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ring on (starts a burst now unless one is already running) or off (the burst playing
    /// finishes, then silence).
    pub fn ring(&mut self, on: bool) {
        self.ringing = on;
        if on && self.ring_pos.is_none() {
            self.ring_pos = Some(0);
        }
    }

    /// One call signal (restarts the pattern if one is playing).
    pub fn signal(&mut self) {
        self.signal_pos = Some(0);
    }

    /// Adds the tones to both channels of interleaved stereo `lr`.
    pub fn mix(&mut self, lr: &mut [f32]) {
        if self.ring_pos.is_none() && self.signal_pos.is_none() {
            return;
        }
        for frame in lr.as_chunks_mut::<2>().0 {
            let mut v = 0.0;
            if let Some(p) = self.ring_pos {
                v += RING.iter().map(|t| t.at(p)).sum::<f32>();
                let p = p + 1;
                self.ring_pos = if !self.ringing && p >= RING_END {
                    None
                } else if p >= RING_PERIOD {
                    Some(0)
                } else {
                    Some(p)
                };
            }
            if let Some(p) = self.signal_pos {
                v += SIGNAL.iter().map(|t| t.at(p)).sum::<f32>();
                self.signal_pos = (p + 1 < SIGNAL_END).then_some(p + 1);
            }
            frame[0] += v;
            frame[1] += v;
        }
    }
}
