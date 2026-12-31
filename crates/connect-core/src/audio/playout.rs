//! Playout (plan decision 5): runs on the core's `cc-playout` thread, never on the IO thread.
//! Decodes from the jitter buffer (FEC from the next packet for a lost frame, PLC otherwise and on
//! an underrun), drops a quiet frame when the jitter drains (under -50 dBFS; -40 dBFS while the
//! device records a probe, over the probe's -45 dBFS bed), mixes the tones, folds to the Comms
//! ear and keeps the render ring holding at least one device period (and at least 5 ms) of PCM.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use rtrb::Producer;

use super::{
    Ctl, DownDecoder, Ear, EarFold, FRAME, Jitter, JitterConfig, PROBE_QUIET_DBFS, Pop, QUIET_DBFS,
    Tones,
};

/// The ring holds at least this many frames when the device period is shorter (5 ms).
const MIN_QUEUED_FRAMES: usize = 240;

pub struct Playout {
    ctl: Arc<Ctl>,
    jitter: Jitter,
    dec: DownDecoder,
    ear: EarFold,
    tones: Tones,
    buf: [f32; 2 * FRAME],
}

impl Playout {
    pub(crate) fn new(ctl: Arc<Ctl>, cfg: JitterConfig) -> Self {
        Self {
            ctl,
            jitter: Jitter::new(cfg),
            dec: DownDecoder::new(),
            ear: EarFold::new(),
            tones: Tones::new(),
            buf: [0.0; 2 * FRAME],
        }
    }

    pub fn jitter(&self) -> &Jitter {
        &self.jitter
    }

    pub fn jitter_mut(&mut self) -> &mut Jitter {
        &mut self.jitter
    }

    pub fn tones_mut(&mut self) -> &mut Tones {
        &mut self.tones
    }

    pub fn set_ear(&mut self, ear: Ear) {
        self.ear.set(ear);
    }

    pub(crate) fn reset(&mut self) {
        self.jitter.reset();
        self.dec.reset();
        self.tones = Tones::new();
    }

    /// Tops up `ring` (interleaved stereo) with whole 10 ms frames until it holds one device
    /// period (the largest render callback of the last ~1 s, at least 5 ms). One frame per pop, so a fill
    /// never pops more than the device is about to play; nothing before the stream has primed.
    pub fn fill(&mut self, ring: &mut Producer<f32>) {
        // For the probe report (Task 12): the target as of this fill.
        self.ctl
            .jitter_target_ms
            .store(self.jitter.target_ms(), Ordering::Relaxed);
        let period =
            (self.ctl.period_frames.load(Ordering::Relaxed) as usize).max(MIN_QUEUED_FRAMES);
        let capacity = ring.buffer().capacity();
        loop {
            let free = ring.slots();
            if capacity - free >= 2 * period || free < 2 * FRAME {
                return;
            }
            let popped = match self.jitter.pop() {
                Pop::Frame(p) => Some((self.dec.decode(Some(p), false, &mut self.buf), true)),
                Pop::Lost { next: Some(p) } => {
                    Some((self.dec.decode(Some(p), true, &mut self.buf), false))
                }
                Pop::Lost { next: None } => {
                    Some((self.dec.decode(None, false, &mut self.buf), false))
                }
                Pop::Empty => None,
            };
            let (decoded, is_frame) = match popped {
                Some(d) => d,
                // Underrun once playing: conceal 10 ms; the late frame plays after it.
                None if self.jitter.started() => {
                    (self.dec.decode(None, false, &mut self.buf), false)
                }
                // Not primed yet: nothing to play.
                None => return,
            };
            if decoded != FRAME {
                self.buf.fill(0.0);
                self.ctl.fault();
            }
            // A device recording a probe drains over the probe's bed (Task 12 review I1).
            let quiet = if self.ctl.probe_rec.load(Ordering::Relaxed) {
                PROBE_QUIET_DBFS
            } else {
                QUIET_DBFS
            };
            if is_frame && self.jitter.drain_below(dbfs(&self.buf), quiet) {
                continue;
            }
            self.tones.mix(&mut self.buf);
            self.ear.apply(&mut self.buf);
            let _ = ring.push_partial_slice(&self.buf);
        }
    }
}

/// RMS level of a block in dBFS.
fn dbfs(x: &[f32]) -> f32 {
    let sum: f32 = x.iter().map(|v| v * v).sum();
    let rms = (sum / x.len().max(1) as f32).sqrt();
    20.0 * rms.max(1e-10).log10()
}
