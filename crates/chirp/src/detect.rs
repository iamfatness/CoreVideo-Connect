//! Matched-filter search for chirp bursts in captured audio.
//!
//! Ported from ZComms `src/audio/correlator.*`. The correlation is normalised, so the result is
//! amplitude-invariant (AGC and output gain on the path do not move a threshold), and the peak is
//! taken on `|corr|`, because a codec round trip can invert polarity.
//!
//! One addition to the port: a window quieter than [`SILENCE_FLOOR_DBFS`] RMS scores zero. A
//! normalised correlation divides by the window's energy, so digital silence plus rounding noise
//! would otherwise be able to score anything.

use realfft::RealFftPlanner;
use realfft::num_complex::Complex;

use crate::signal::{SignalParams, burst_len, db_to_linear, make_burst};

/// Windows below this RMS level never match.
pub const SILENCE_FLOOR_DBFS: f64 = -100.0;

/// Detection gates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DetectorConfig {
    /// A burst that survives a codec correlates well above this; it rejects windows that hold
    /// only the noise bed.
    pub min_peak: f64,
    /// Peak-to-sidelobe ratio: a true match towers over its own sidelobes, noise does not.
    pub min_psr: f64,
    /// The sidelobe search excludes +/- this around the peak.
    pub guard_ms: f64,
}

impl Default for DetectorConfig {
    fn default() -> Self {
        Self {
            min_peak: 0.15,
            min_psr: 3.0,
            guard_ms: 2.0,
        }
    }
}

/// Best match of one needle in a haystack.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Detection {
    /// `peak >= min_peak && psr >= min_psr`.
    pub found: bool,
    /// Sub-sample lag of the needle's first sample, relative to the start of the haystack.
    pub lag_samples: f64,
    /// Normalised `|correlation|` at the peak, `0..=1`.
    pub peak: f64,
    /// Peak-to-sidelobe ratio, the confidence metric.
    pub psr: f64,
}

/// PSR reported when the search range leaves no sidelobe to compare against.
const PSR_NO_SIDELOBE: f64 = 999.0;

/// Slides `needle` over `hay` and returns the best match over lags `0..=hay.len() - needle.len()`.
pub fn find_burst(hay: &[f32], needle: &[f32], cfg: &DetectorConfig, rate: u32) -> Detection {
    let Some(corr) = normalized_xcorr(hay, needle, rate) else {
        return Detection::default();
    };
    let (peak_idx, &peak) = corr
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .expect("at least one lag");
    let guard = guard_samples(cfg, rate);
    let psr = psr(&corr, peak_idx, peak, 0, corr.len(), guard);
    Detection {
        found: peak >= cfg.min_peak && psr >= cfg.min_psr,
        lag_samples: peak_idx as f64 + parabolic_offset(&corr, peak_idx),
        peak,
        psr,
    }
}

/// Every probe burst (up and down) in `hay`, as onset times in seconds from its first sample,
/// sorted. Each detection must pass the same gates as [`find_burst`], with the sidelobes taken
/// from +/- half a period around the peak. Candidates within half a period of a stronger one are
/// suppressed, so two overlapping probes with the same period merge into one detection: run probes
/// sequentially, or use [`find_burst`] per window.
pub fn detect_onsets(hay: &[f32], p: &SignalParams, cfg: &DetectorConfig, rate: u32) -> Vec<f64> {
    let half_period = ((p.period_ms * rate as f64 / 2000.0) as usize).max(1);
    let guard = guard_samples(cfg, rate);
    // (lag, peak)
    let mut hits: Vec<(f64, f64)> = Vec::new();

    for up in [true, false] {
        let needle = make_burst(p, up, rate);
        let Some(corr) = normalized_xcorr(hay, &needle, rate) else {
            continue;
        };
        // Greedy: strongest candidate first, everything within half a period of a taken
        // candidate belongs to it.
        let mut candidates: Vec<usize> = (0..corr.len())
            .filter(|&i| corr[i] >= cfg.min_peak)
            .collect();
        candidates.sort_by(|&a, &b| corr[b].total_cmp(&corr[a]).then(a.cmp(&b)));
        let mut taken: Vec<usize> = Vec::new();
        for idx in candidates {
            if taken.iter().any(|&t| t.abs_diff(idx) <= half_period) {
                continue;
            }
            taken.push(idx);
            let lo = idx.saturating_sub(half_period);
            let hi = (idx + half_period + 1).min(corr.len());
            if psr(&corr, idx, corr[idx], lo, hi, guard) >= cfg.min_psr {
                hits.push((idx as f64 + parabolic_offset(&corr, idx), corr[idx]));
            }
        }
    }

    hits.sort_by(|a, b| a.0.total_cmp(&b.0));
    // An up and a down needle claiming the same burst: keep the stronger. Cross-matches peak
    // below `min_peak`, so this only guards against a future change of the gates.
    let burst = burst_len(p, rate) as f64;
    let mut merged: Vec<(f64, f64)> = Vec::with_capacity(hits.len());
    for h in hits {
        match merged.last_mut() {
            Some(last) if h.0 - last.0 < burst => {
                if h.1 > last.1 {
                    *last = h;
                }
            }
            _ => merged.push(h),
        }
    }
    merged
        .into_iter()
        .map(|(lag, _)| lag / rate as f64)
        .collect()
}

fn guard_samples(cfg: &DetectorConfig, rate: u32) -> usize {
    (cfg.guard_ms * rate as f64 / 1000.0) as usize
}

/// Peak over the largest `corr[lo..hi]` value further than `guard` from `peak_idx`.
fn psr(corr: &[f64], peak_idx: usize, peak: f64, lo: usize, hi: usize, guard: usize) -> f64 {
    let sidelobe = corr[lo..hi]
        .iter()
        .enumerate()
        .filter(|(i, _)| (lo + i).abs_diff(peak_idx) > guard)
        .map(|(_, &v)| v)
        .fold(0.0f64, f64::max);
    if sidelobe > 1e-12 {
        peak / sidelobe
    } else if peak > 0.0 {
        PSR_NO_SIDELOBE
    } else {
        0.0
    }
}

/// Sub-sample offset of the peak by a parabola through its two neighbours.
fn parabolic_offset(corr: &[f64], i: usize) -> f64 {
    if i == 0 || i + 1 >= corr.len() {
        return 0.0;
    }
    let (y0, y1, y2) = (corr[i - 1], corr[i], corr[i + 1]);
    let denom = y0 - 2.0 * y1 + y2;
    if denom.abs() <= 1e-12 {
        return 0.0;
    }
    let offset = 0.5 * (y0 - y2) / denom;
    if (-1.0..=1.0).contains(&offset) {
        offset
    } else {
        0.0
    }
}

/// Normalised `|cross-correlation|` for every lag, or `None` when there is no lag to search or
/// the needle is silent. Haystacks over one second use FFT correlation.
fn normalized_xcorr(hay: &[f32], needle: &[f32], rate: u32) -> Option<Vec<f64>> {
    let n = needle.len();
    if n == 0 || hay.len() < n {
        return None;
    }
    let needle_energy: f64 = needle.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
    if needle_energy <= 0.0 {
        return None;
    }
    let needle_norm = needle_energy.sqrt();
    let floor = n as f64 * db_to_linear(SILENCE_FLOOR_DBFS).powi(2);

    let mut corr = if hay.len() > rate as usize {
        xcorr_fft(hay, needle)
    } else {
        xcorr_direct(hay, needle)
    };
    let energy = window_energies(hay, n);
    for (c, &e) in corr.iter_mut().zip(&energy) {
        *c = if e > floor {
            (*c / (needle_norm * e.sqrt())).abs()
        } else {
            0.0
        };
    }
    Some(corr)
}

/// Sum of squares of every `n`-sample window. A running sum, re-summed exactly every
/// `RESYNC` lags so floating-point drift cannot accumulate over long captures.
fn window_energies(hay: &[f32], n: usize) -> Vec<f64> {
    const RESYNC: usize = 4096;
    let sq = |v: f32| f64::from(v) * f64::from(v);
    let lags = hay.len() - n + 1;
    let mut out = Vec::with_capacity(lags);
    let mut e = 0.0;
    for lag in 0..lags {
        if lag % RESYNC == 0 {
            e = hay[lag..lag + n].iter().map(|&v| sq(v)).sum();
        } else {
            e += sq(hay[lag + n - 1]) - sq(hay[lag - 1]);
            e = e.max(0.0);
        }
        out.push(e);
    }
    out
}

/// Raw `sum_i hay[lag + i] * needle[i]` for every lag.
fn xcorr_direct(hay: &[f32], needle: &[f32]) -> Vec<f64> {
    let lags = hay.len() - needle.len() + 1;
    (0..lags)
        .map(|lag| {
            hay[lag..lag + needle.len()]
                .iter()
                .zip(needle)
                .map(|(&h, &p)| f64::from(h) * f64::from(p))
                .sum()
        })
        .collect()
}

/// Same as [`xcorr_direct`] by overlap-save FFT blocks, so memory stays bounded by the block size
/// whatever the haystack length.
fn xcorr_fft(hay: &[f32], needle: &[f32]) -> Vec<f64> {
    let n = needle.len();
    let lags = hay.len() - n + 1;
    let nfft = (4 * n).next_power_of_two().max(1 << 15);
    let step = nfft - n + 1; // valid (non-wrapped) lags per block

    let mut planner = RealFftPlanner::<f64>::new();
    let fwd = planner.plan_fft_forward(nfft);
    let inv = planner.plan_fft_inverse(nfft);

    let mut buf = fwd.make_input_vec();
    for (b, &v) in buf.iter_mut().zip(needle) {
        *b = f64::from(v);
    }
    let mut needle_spec = fwd.make_output_vec();
    fwd.process(&mut buf, &mut needle_spec)
        .expect("FFT buffers sized by the planner");
    let needle_spec: Vec<Complex<f64>> = needle_spec.iter().map(|c| c.conj()).collect();

    let mut spec = fwd.make_output_vec();
    let mut time = inv.make_output_vec();
    let scale = 1.0 / nfft as f64;
    let mut out = Vec::with_capacity(lags);
    let mut start = 0;
    while start < lags {
        let end = (start + nfft).min(hay.len());
        buf.fill(0.0);
        for (b, &v) in buf.iter_mut().zip(&hay[start..end]) {
            *b = f64::from(v);
        }
        fwd.process(&mut buf, &mut spec)
            .expect("FFT buffers sized by the planner");
        for (s, p) in spec.iter_mut().zip(&needle_spec) {
            *s *= p;
        }
        // The DC and Nyquist bins of a real signal's spectrum are real; drop rounding residue
        // so the inverse transform accepts them.
        spec[0].im = 0.0;
        let last = spec.len() - 1;
        spec[last].im = 0.0;
        inv.process(&mut spec, &mut time)
            .expect("FFT buffers sized by the planner");
        let take = step.min(lags - start);
        out.extend(time[..take].iter().map(|&v| v * scale));
        start += step;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signal::NoiseBed;

    #[test]
    fn fft_matches_direct() {
        let p = SignalParams::default();
        let needle = make_burst(&p, true, 48_000);
        let mut hay = vec![0.0f32; 80_000];
        NoiseBed::new(-20.0, 3).fill(&mut hay);
        for (h, b) in hay[40_000..].iter_mut().zip(&needle) {
            *h += b;
        }
        let direct = xcorr_direct(&hay, &needle);
        let fft = xcorr_fft(&hay, &needle);
        assert_eq!(direct.len(), fft.len());
        let worst = direct
            .iter()
            .zip(&fft)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f64, f64::max);
        assert!(worst < 1e-9, "worst difference {worst}");
    }

    #[test]
    fn window_energies_match_exact_sums() {
        let mut hay = vec![0.0f32; 20_000];
        NoiseBed::new(-6.0, 9).fill(&mut hay);
        let e = window_energies(&hay, 1920);
        for lag in [0, 1, 4095, 4096, 4097, 18_080] {
            let exact: f64 = hay[lag..lag + 1920]
                .iter()
                .map(|&v| f64::from(v) * f64::from(v))
                .sum();
            assert!((e[lag] - exact).abs() < 1e-9 * exact.max(1.0), "lag {lag}");
        }
    }

    #[test]
    fn needle_longer_than_haystack_is_not_found() {
        let p = SignalParams::default();
        let needle = make_burst(&p, true, 48_000);
        let d = find_burst(&needle[..100], &needle, &DetectorConfig::default(), 48_000);
        assert!(!d.found);
    }
}
