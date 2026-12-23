//! Rejection: structured audio that is not a probe chirp is never reported as one. The isolation
//! gates (connect-server `tests/e2e.rs`) count any detection at a listener who must not hear as a
//! failure, so the detector must not fire on tones, clicks, clipping or speech-like sound, raw or
//! after an Opus round trip.

use chirp::{DetectorConfig, NoiseBed, SignalParams, detect_onsets, make_burst};
use std::f64::consts::PI;

const RATE: u32 = 48_000;
const SECONDS: f64 = 10.0;

fn len() -> usize {
    (SECONDS * RATE as f64) as usize
}

fn db(dbfs: f64) -> f64 {
    10f64.powf(dbfs / 20.0)
}

/// The probes the detector runs with: the contract defaults, and the e2e gates' 500 ms cadence
/// (connect-server `tests/e2e.rs`).
fn probes() -> [SignalParams; 2] {
    [
        SignalParams::default(),
        SignalParams {
            period_ms: 500.0,
            ..SignalParams::default()
        },
    ]
}

/// Every onset `detect_onsets` reports for probe `p`, with the default gates.
fn onsets(x: &[f32], p: &SignalParams) -> Vec<f64> {
    detect_onsets(x, p, &DetectorConfig::default(), RATE)
}

/// Opus mono VOIP, 10 ms frames, 32 kbit/s, FEC on (the uplink settings), then decoded.
fn opus_round_trip(x: &[f32]) -> Vec<f32> {
    let mut enc = opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::Voip).unwrap();
    enc.set_bitrate(opus::Bitrate::Bits(32_000)).unwrap();
    enc.set_inband_fec(true).unwrap();
    let mut dec = opus::Decoder::new(RATE, opus::Channels::Mono).unwrap();
    let mut out = Vec::with_capacity(x.len());
    let mut pkt = [0u8; 1500];
    let mut pcm = [0f32; 480];
    for f in x.as_chunks::<480>().0 {
        let n = enc.encode_float(f, &mut pkt).unwrap();
        let m = dec.decode_float(&pkt[..n], &mut pcm, false).unwrap();
        out.extend_from_slice(&pcm[..m]);
    }
    out
}

/// Rejects `x`, raw and through Opus. Control: the same signal with one probe burst added at 5 s
/// yields exactly that onset, so a rejection is the detector's judgement, not a dead pipeline.
fn assert_rejected(what: &str, x: &[f32]) {
    let at = 5 * RATE as usize;
    let mut planted = x.to_vec();
    for (h, b) in planted[at..]
        .iter_mut()
        .zip(make_burst(&SignalParams::default(), true, RATE))
    {
        *h += b;
    }
    let coded_x = opus_round_trip(x);
    for p in probes() {
        let period = p.period_ms;
        let control = onsets(&planted, &p);
        assert!(
            control.len() == 1 && (control[0] - 5.0).abs() < 0.001,
            "{what} (period {period} ms): control burst at 5 s gave {control:?}"
        );
        let raw = onsets(x, &p);
        assert!(
            raw.is_empty(),
            "{what} (period {period} ms): {} false onsets {raw:?}",
            raw.len()
        );
        let coded = onsets(&coded_x, &p);
        assert!(
            coded.is_empty(),
            "{what} through Opus (period {period} ms): {} false onsets {coded:?}",
            coded.len()
        );
    }
}

fn tone(hz: f64, dbfs: f64) -> Vec<f32> {
    let a = db(dbfs);
    (0..len())
        .map(|i| (a * (2.0 * PI * hz * i as f64 / RATE as f64).sin()) as f32)
        .collect()
}

#[test]
fn steady_tones_1_to_3_khz_rejected() {
    for hz in [1000.0, 1500.0, 2000.0, 2500.0, 3000.0] {
        assert_rejected(&format!("{hz} Hz tone"), &tone(hz, -12.0));
    }
}

#[test]
fn click_train_rejected() {
    // Single-sample clicks every 50 ms, alone and on the comfort-noise bed, both polarities.
    for bed in [false, true] {
        let mut x = vec![0.0f32; len()];
        if bed {
            NoiseBed::new(SignalParams::default().bed_dbfs, 11).fill(&mut x);
        }
        for (k, i) in (0..len()).step_by(RATE as usize / 20).enumerate() {
            x[i] += if k % 2 == 0 { 0.9 } else { -0.9 };
        }
        assert_rejected(&format!("click train (bed {bed})"), &x);
    }
}

#[test]
fn clipped_square_wave_rejected() {
    // A 250 Hz sine driven 20 dB into a +/-0.5 clip: a square wave with every odd harmonic in the
    // chirp's band.
    for hz in [250.0, 700.0] {
        let x: Vec<f32> = tone(hz, 8.0).iter().map(|v| v.clamp(-0.5, 0.5)).collect();
        assert_rejected(&format!("{hz} Hz clipped square"), &x);
    }
}

/// Second-order band-pass (RBJ cookbook, constant 0 dB peak gain).
struct BandPass {
    b0: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

impl BandPass {
    fn new(center_hz: f64, q: f64) -> Self {
        let w0 = 2.0 * PI * center_hz / RATE as f64;
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: alpha / a0,
            b2: -alpha / a0,
            a1: -2.0 * w0.cos() / a0,
            a2: (1.0 - alpha) / a0,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    fn run(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.b2 * self.x2 - self.a1 * self.y1 - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

#[test]
fn speech_like_band_limited_noise_bursts_rejected() {
    // Noise shaped like voiced speech: three formant-ish band-passes (500, 1500, 2500 Hz) inside
    // 300-3400 Hz, cut into syllables of 80-320 ms with raised-cosine edges and gaps, at about
    // -12 dBFS peak. Two seeds.
    for seed in [21u32, 22] {
        let mut white = vec![0.0f32; len()];
        NoiseBed::new(0.0, seed).fill(&mut white);
        let mut formants = [
            BandPass::new(500.0, 2.0),
            BandPass::new(1500.0, 3.0),
            BandPass::new(2500.0, 3.0),
        ];
        let shaped: Vec<f64> = white
            .iter()
            .map(|&v| formants.iter_mut().map(|f| f.run(v as f64)).sum())
            .collect();
        let peak = shaped.iter().fold(0.0f64, |m, v| m.max(v.abs()));

        // Syllable envelope from a second deterministic sequence.
        let mut lcg = seed.wrapping_mul(2_654_435_761);
        let mut next = |lo: usize, hi: usize| {
            lcg = lcg.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            lo + (lcg as usize >> 8) % (hi - lo)
        };
        let mut env = vec![0.0f64; len()];
        let mut i = 0;
        while i < len() {
            let on = next(80, 320) * RATE as usize / 1000;
            let gap = next(40, 200) * RATE as usize / 1000;
            for k in 0..on.min(len() - i) {
                env[i + k] = (PI * k as f64 / on as f64).sin().powi(2);
            }
            i += on + gap;
        }
        let x: Vec<f32> = shaped
            .iter()
            .zip(&env)
            .map(|(s, e)| (db(-12.0) * s / peak * e) as f32)
            .collect();
        assert_rejected(&format!("speech-like bursts (seed {seed})"), &x);
    }
}
