//! The probe signal: a ramped chirp burst on a low comfort-noise bed.
//!
//! Ported from ZComms `src/audio/signal.*`. Three constraints shaped it:
//!
//! - A chirp, not a tone. A 40 ms sweep has a sharp autocorrelation peak; a continuous tone
//!   correlates with every one of its own periods and gives no unambiguous arrival time.
//! - Ramped (Tukey) edges, so the burst never clicks through a codec.
//! - A comfort-noise bed between bursts, so VAD/DTX and noise gates on the path keep streaming
//!   and a gated burst cannot pass for "no signal".

use std::f64::consts::PI;

/// Probe shape. The defaults are the measurement contract; change them only with the tests.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SignalParams {
    /// Burst length (two 20 ms frames, four 10 ms frames).
    pub burst_ms: f64,
    /// Raised-cosine edge length.
    pub ramp_ms: f64,
    /// Sweep start, inside the band a speech codec preserves.
    pub f_start_hz: f64,
    /// Sweep end.
    pub f_end_hz: f64,
    /// Burst level.
    pub burst_dbfs: f64,
    /// Comfort-noise bed level: holds VAD open, stays inaudible.
    pub bed_dbfs: f64,
    /// Burst cadence.
    pub period_ms: f64,
}

impl Default for SignalParams {
    fn default() -> Self {
        Self {
            burst_ms: 40.0,
            ramp_ms: 8.0,
            f_start_hz: 500.0,
            f_end_hz: 3500.0,
            burst_dbfs: -12.0,
            bed_dbfs: -45.0,
            period_ms: 2000.0,
        }
    }
}

/// Seed of the probe's noise bed, so a failed run is replayable.
pub const DEFAULT_SEED: u32 = 0x5EED;

pub(crate) fn db_to_linear(dbfs: f64) -> f64 {
    10f64.powf(dbfs / 20.0)
}

/// Length of one burst in samples at `rate`.
pub fn burst_len(p: &SignalParams, rate: u32) -> usize {
    (p.burst_ms * rate as f64 / 1000.0) as usize
}

/// One burst waveform in `[-1, 1]`. `up` selects an ascending or descending sweep; consecutive
/// probe bursts alternate so a detection can never match the wrong emission.
pub fn make_burst(p: &SignalParams, up: bool, rate: u32) -> Vec<f32> {
    let fs = rate as f64;
    let n = burst_len(p, rate);
    let ramp = ((p.ramp_ms * fs / 1000.0) as usize).min(n / 2);
    let amp = db_to_linear(p.burst_dbfs);
    let duration_s = n as f64 / fs;
    let (f0, f1) = if up {
        (p.f_start_hz, p.f_end_hz)
    } else {
        (p.f_end_hz, p.f_start_hz)
    };
    let sweep = (f1 - f0) / duration_s; // Hz per second

    (0..n)
        .map(|i| {
            let t = i as f64 / fs;
            // Phase of a linear sweep is the integral of its instantaneous frequency.
            let phase = 2.0 * PI * (f0 * t + 0.5 * sweep * t * t);
            // Tukey window: raised cosine in, flat, raised cosine out.
            let w = if ramp == 0 {
                1.0
            } else if i < ramp {
                0.5 * (1.0 - (PI * i as f64 / ramp as f64).cos())
            } else if i >= n - ramp {
                let k = n - 1 - i;
                0.5 * (1.0 - (PI * k as f64 / ramp as f64).cos())
            } else {
                1.0
            };
            (amp * w * phase.sin()) as f32
        })
        .collect()
}

/// Deterministic uniform noise bed (xorshift32), so every run is reproducible.
#[derive(Debug, Clone)]
pub struct NoiseBed {
    state: u32,
    amplitude: f32,
}

impl NoiseBed {
    /// Noise with peak amplitude `dbfs`. A zero seed is replaced by 1 (xorshift sticks at 0).
    pub fn new(dbfs: f64, seed: u32) -> Self {
        Self {
            state: if seed == 0 { 1 } else { seed },
            amplitude: db_to_linear(dbfs) as f32,
        }
    }

    /// Overwrites `out` with the next `out.len()` noise samples.
    pub fn fill(&mut self, out: &mut [f32]) {
        for v in out {
            self.state ^= self.state << 13;
            self.state ^= self.state >> 17;
            self.state ^= self.state << 5;
            let u = (self.state as f64 / 4_294_967_296.0) * 2.0 - 1.0;
            *v = u as f32 * self.amplitude;
        }
    }
}

/// A `seconds`-long probe: the noise bed with a burst every `period_ms`, alternating up (first)
/// and down. The first burst starts a quarter period in, so a codec has warmed up before it;
/// only bursts that fit completely are emitted. Returns the samples and each burst's onset in
/// seconds (an exact sample position divided by `rate`).
///
/// # Panics
///
/// If `p.period_ms` is not positive.
pub fn make_probe(p: &SignalParams, seconds: f64, rate: u32) -> (Vec<f32>, Vec<f64>) {
    assert!(p.period_ms > 0.0, "period_ms must be positive");
    let fs = rate as f64;
    let total = (seconds * fs).round().max(0.0) as usize;
    let mut out = vec![0.0f32; total];
    NoiseBed::new(p.bed_dbfs, DEFAULT_SEED).fill(&mut out);

    let up = make_burst(p, true, rate);
    let down = make_burst(p, false, rate);
    let mut onsets = Vec::new();
    for k in 0usize.. {
        let start_ms = p.period_ms * (0.25 + k as f64);
        let start = (start_ms * fs / 1000.0).round() as usize;
        let burst = if k % 2 == 0 { &up } else { &down };
        if start + burst.len() > total {
            break;
        }
        for (o, b) in out[start..start + burst.len()].iter_mut().zip(burst) {
            *o += b;
        }
        onsets.push(start as f64 / fs);
    }
    (out, onsets)
}

/// Float sample to 16-bit PCM, clamped. Scales by 32767 so +1.0 cannot wrap.
pub fn float_to_pcm16(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * 32767.0).round() as i16
}
