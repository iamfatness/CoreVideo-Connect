//! Detector contract: finds every real burst at the right time and never invents one.

use chirp::{
    DetectorConfig, NoiseBed, SignalParams, detect_onsets, find_burst, make_burst, make_probe,
};

const RATE: u32 = 48_000;

/// `seconds` of the -45 dBFS comfort-noise bed.
fn bed(seconds: f64, seed: u32) -> Vec<f32> {
    let p = SignalParams::default();
    let mut out = vec![0.0f32; (seconds * RATE as f64) as usize];
    NoiseBed::new(p.bed_dbfs, seed).fill(&mut out);
    out
}

fn plant(hay: &mut [f32], burst: &[f32], at: usize, gain: f32) {
    for (h, b) in hay[at..at + burst.len()].iter_mut().zip(burst) {
        *h += b * gain;
    }
}

#[test]
fn burst_found_at_exact_lag() {
    let p = SignalParams::default();
    let up = make_burst(&p, true, RATE);
    let mut hay = bed(1.0, 1);
    plant(&mut hay, &up, 12_345, 1.0);
    let d = find_burst(&hay, &up, &DetectorConfig::default(), RATE);
    assert!(d.found, "{d:?}");
    assert!((d.lag_samples - 12_345.0).abs() < 1.0, "{d:?}");
}

#[test]
fn polarity_inverted_still_found() {
    let p = SignalParams::default();
    let up = make_burst(&p, true, RATE);
    let mut hay = bed(1.0, 2);
    plant(&mut hay, &up, 20_000, -1.0);
    let d = find_burst(&hay, &up, &DetectorConfig::default(), RATE);
    assert!(d.found, "{d:?}");
    assert!((d.lag_samples - 20_000.0).abs() < 1.0, "{d:?}");
}

#[test]
fn amplitude_scaled_by_0_05_still_found() {
    let p = SignalParams::default();
    let up = make_burst(&p, true, RATE);
    let mut hay = bed(1.0, 3);
    plant(&mut hay, &up, 7_000, 0.05);
    let d = find_burst(&hay, &up, &DetectorConfig::default(), RATE);
    assert!(d.found, "{d:?}");
    assert!((d.lag_samples - 7_000.0).abs() < 1.0, "{d:?}");
}

#[test]
fn pure_noise_not_found() {
    let p = SignalParams::default();
    let cfg = DetectorConfig::default();
    for seed in [5, 6, 7] {
        let hay = bed(10.0, seed);
        let onsets = detect_onsets(&hay, &p, &cfg, RATE);
        assert!(onsets.is_empty(), "seed {seed}: invented onsets {onsets:?}");
        for up in [true, false] {
            let d = find_burst(&hay, &make_burst(&p, up, RATE), &cfg, RATE);
            assert!(!d.found, "seed {seed} up {up}: {d:?}");
        }
    }
}

#[test]
fn digital_silence_not_found() {
    let p = SignalParams::default();
    let cfg = DetectorConfig::default();
    let hay = vec![0.0f32; 3 * RATE as usize];
    assert!(detect_onsets(&hay, &p, &cfg, RATE).is_empty());
    assert!(!find_burst(&hay, &make_burst(&p, true, RATE), &cfg, RATE).found);
}

#[test]
fn up_and_down_bursts_do_not_cross_match() {
    let p = SignalParams::default();
    let cfg = DetectorConfig::default();
    let up = make_burst(&p, true, RATE);
    let down = make_burst(&p, false, RATE);
    let mut hay = bed(1.0, 8);
    plant(&mut hay, &down, 10_000, 1.0);
    let d = find_burst(&hay, &up, &cfg, RATE);
    assert!(d.peak < 0.15, "{d:?}");
    assert!(!d.found, "{d:?}");
    let mut hay = bed(1.0, 9);
    plant(&mut hay, &up, 10_000, 1.0);
    let d = find_burst(&hay, &down, &cfg, RATE);
    assert!(d.peak < 0.15, "{d:?}");
}

#[test]
fn long_haystack_uses_fft_and_keeps_exact_lag() {
    // Over 1 s, so the FFT path runs; the answer must match the direct path's precision.
    let p = SignalParams::default();
    let down = make_burst(&p, false, RATE);
    let mut hay = bed(5.0, 10);
    let at = 3 * RATE as usize + 777;
    plant(&mut hay, &down, at, 0.3);
    let d = find_burst(&hay, &down, &DetectorConfig::default(), RATE);
    assert!(d.found, "{d:?}");
    assert!((d.lag_samples - at as f64).abs() < 1.0, "{d:?}");
}

#[test]
fn clean_probe_every_onset_recovered() {
    let p = SignalParams::default();
    let (probe, truth) = make_probe(&p, 12.0, RATE);
    assert_eq!(truth.len(), 6, "{truth:?}");
    let got = detect_onsets(&probe, &p, &DetectorConfig::default(), RATE);
    assert_eq!(got.len(), truth.len(), "got {got:?} truth {truth:?}");
    for (g, t) in got.iter().zip(&truth) {
        assert!((g - t).abs() < 1.0 / RATE as f64, "got {g} truth {t}");
    }
}

#[test]
fn opus_roundtrip_detected() {
    const FRAME: usize = 480; // 10 ms at 48 kHz
    let p = SignalParams::default();
    let (probe, truth) = make_probe(&p, 10.0, RATE);

    let mut enc = opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::Voip).unwrap();
    enc.set_bitrate(opus::Bitrate::Bits(32_000)).unwrap();
    enc.set_inband_fec(true).unwrap();
    enc.set_dtx(false).unwrap();
    let lookahead = enc.get_lookahead().unwrap() as usize;
    let mut dec = opus::Decoder::new(RATE, opus::Channels::Mono).unwrap();

    // Pad so the codec delay does not push the last burst off the end.
    let mut input = probe.clone();
    input.resize((probe.len() + lookahead).div_ceil(FRAME) * FRAME, 0.0);
    let mut decoded = Vec::with_capacity(input.len());
    let mut packet = [0u8; 1500];
    let mut pcm = [0.0f32; FRAME];
    for frame in input.as_chunks::<FRAME>().0 {
        let len = enc.encode_float(frame, &mut packet).unwrap();
        let n = dec.decode_float(&packet[..len], &mut pcm, false).unwrap();
        assert_eq!(n, FRAME);
        decoded.extend_from_slice(&pcm);
    }
    // The decoder output lags the input by exactly the encoder lookahead.
    let aligned = &decoded[lookahead..];

    let got = detect_onsets(aligned, &p, &DetectorConfig::default(), RATE);
    assert_eq!(got.len(), truth.len(), "got {got:?} truth {truth:?}");
    for (g, t) in got.iter().zip(&truth) {
        assert!((g - t).abs() <= 0.5e-3, "got {g} truth {t}");
    }
}
