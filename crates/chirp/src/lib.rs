//! Chirp probe signal and matched-filter detector, ported from ZComms `src/audio/signal.*` and
//! `src/audio/correlator.*`.
//!
//! [`make_probe`] builds a comfort-noise bed with a 40 ms chirp burst every period, alternating
//! up and down sweeps. [`find_burst`] locates one burst by normalised cross-correlation;
//! [`detect_onsets`] finds every burst in a capture. Channel-isolation tests rely on it never
//! reporting a burst that is not there, and latency tests on sub-sample timing.

mod detect;
mod signal;
pub mod wav;

pub use detect::{Detection, DetectorConfig, SILENCE_FLOOR_DBFS, detect_onsets, find_burst};
pub use signal::{
    DEFAULT_SEED, NoiseBed, SignalParams, burst_len, float_to_pcm16, make_burst, make_probe,
};
