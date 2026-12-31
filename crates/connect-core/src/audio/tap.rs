//! The probe's device side (plan Task 12, decision 17): the generator that replaces the capture
//! while probe mode is on, and the rings that carry what the probe needs off the IO threads.
//!
//! - Capture: [`ProbeGen`] writes the chirp probe (`chirp::SignalParams::default()`: a 40 ms burst
//!   every 2000 ms on a -45 dBFS bed, alternating up and down, the first a quarter period in) over
//!   the mic samples before they reach the uplink frames, and pushes the host time of every burst's
//!   first sample to the emission ring. The mic never reaches a frame while it is on.
//! - Render: while recording, every callback's output (mono, (L + R) / 2) goes to the tap ring and
//!   one [`Mark`] (host time of its first sample, frame count) to the mark ring, samples first.
//!
//! Both are wait-free and allocation-free: everything is allocated when the pipe is made. The
//! consumer side, [`ProbeTap`], belongs to the probe thread (`cc-probe`, `crate::probe`), which
//! detects the bursts heard and maps both to the node's clock.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use chirp::{NoiseBed, SignalParams, make_burst};
use rtrb::{Consumer, Producer, RingBuffer};

use super::{Ctl, DeviceLatency, RATE, samples_ns};

/// Emission ring: about 2 minutes of bursts; the probe thread drains it every 50 ms.
const EMIT_SLOTS: usize = 64;
/// Tap ring: 2 s of mono output.
const TAP_SAMPLES: usize = 2 * RATE as usize;
/// Mark ring: one per render callback, 2 s of 1 ms callbacks.
const MARK_SLOTS: usize = 2048;
/// The drain level of a device recording a probe (Task 12 review I1): 5 dB over the probe's
/// -45 dBFS bed and far under its -12 dBFS bursts, so only bed frames drain. Through the Opus
/// chain the bed decodes to about -51 dBFS, right at `QUIET_DBFS` (-50, the level speech drains
/// at in its pauses), so without this level whether a probe drains at all depends on the codec
/// build; with it the probe drains as speech does.
pub const PROBE_QUIET_DBFS: f32 = -40.0;
/// Largest block the generator writes at once (the C ABI's largest callback).
pub(crate) const GEN_BLOCK: usize = super::ffi::CC_MAX_FRAMES as usize;

/// One render callback in the tap ring: `frames` samples whose first played at `host_ns`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mark {
    pub host_ns: u64,
    pub frames: u32,
}

/// The probe signal, generated a block at a time on the capture thread.
pub(crate) struct ProbeGen {
    up: Box<[f32]>,
    down: Box<[f32]>,
    bed: NoiseBed,
    bed_dbfs: f64,
    period_samples: f64,
    /// Samples generated since the probe started.
    n: u64,
    /// The next burst not yet fully written.
    k: u64,
    /// The generation being generated (`Ctl::probe_gen`).
    pub(crate) generation: u32,
    /// Scratch for one block (taken out while a block is pushed).
    pub(crate) scratch: Box<[f32]>,
    emits: Producer<u64>,
}

impl ProbeGen {
    fn new(emits: Producer<u64>) -> ProbeGen {
        let p = SignalParams::default();
        ProbeGen {
            up: make_burst(&p, true, RATE).into_boxed_slice(),
            down: make_burst(&p, false, RATE).into_boxed_slice(),
            bed: NoiseBed::new(p.bed_dbfs, chirp::DEFAULT_SEED),
            bed_dbfs: p.bed_dbfs,
            period_samples: p.period_ms * f64::from(RATE) / 1000.0,
            n: 0,
            k: 0,
            generation: 0,
            scratch: vec![0.0; GEN_BLOCK].into_boxed_slice(),
            emits,
        }
    }

    /// Back to the start of the probe (the first burst a quarter period from now).
    pub(crate) fn restart(&mut self, generation: u32) {
        self.bed = NoiseBed::new(self.bed_dbfs, chirp::DEFAULT_SEED);
        self.n = 0;
        self.k = 0;
        self.generation = generation;
    }

    /// First sample of burst `k`.
    fn onset(&self, k: u64) -> u64 {
        ((0.25 + k as f64) * self.period_samples).round() as u64
    }

    /// Fills `out` with the next samples of the probe, whose first sample is captured at
    /// `first_ns`; every burst starting in it is pushed to the emission ring (a full ring drops it).
    pub(crate) fn fill(&mut self, out: &mut [f32], first_ns: u64) {
        self.bed.fill(out);
        let (from, to) = (self.n, self.n + out.len() as u64);
        loop {
            let on = self.onset(self.k);
            if on >= to {
                break;
            }
            let burst = if self.k.is_multiple_of(2) {
                &self.up
            } else {
                &self.down
            };
            let end = on + burst.len() as u64;
            let a = on.max(from);
            let b = end.min(to);
            for s in a..b {
                out[(s - from) as usize] += burst[(s - on) as usize];
            }
            if on >= from {
                let _ = self.emits.push(first_ns + samples_ns(on - from));
            }
            if end <= to {
                self.k += 1;
            } else {
                break;
            }
        }
        self.n = to;
    }
}

/// The render end's half of the tap.
pub(crate) struct TapIn {
    samples: Producer<f32>,
    marks: Producer<Mark>,
}

impl TapIn {
    /// One callback's interleaved stereo output, as mono; the whole callback or nothing (a full
    /// ring counts a drop).
    pub(crate) fn push(&mut self, ctl: &Ctl, lr: &[f32], first_ns: u64) {
        let frames = lr.len() / 2;
        if frames == 0 {
            return;
        }
        if self.samples.slots() < frames || self.marks.slots() == 0 {
            ctl.probe_drops.fetch_add(1, Ordering::Relaxed);
            return;
        }
        if let Ok(c) = self.samples.write_chunk_uninit(frames) {
            c.fill_from_iter(lr.as_chunks::<2>().0.iter().map(|f| 0.5 * (f[0] + f[1])));
        }
        let _ = self.marks.push(Mark {
            host_ns: first_ns,
            frames: frames as u32,
        });
    }
}

/// The device ends' probe parts and the tap, made with every pipe.
pub(crate) fn probe_parts(ctl: Arc<Ctl>) -> (ProbeGen, TapIn, ProbeTap) {
    let (emit_tx, emit_rx) = RingBuffer::new(EMIT_SLOTS);
    let (tap_tx, tap_rx) = RingBuffer::new(TAP_SAMPLES);
    let (mark_tx, mark_rx) = RingBuffer::new(MARK_SLOTS);
    (
        ProbeGen::new(emit_tx),
        TapIn {
            samples: tap_tx,
            marks: mark_tx,
        },
        ProbeTap {
            ctl,
            emits: emit_rx,
            samples: tap_rx,
            marks: mark_rx,
        },
    )
}

/// The probe's view of the audio path: switches probe mode on the device ends and reads what they
/// recorded. Owned by the client; one probe thread at a time holds it.
pub struct ProbeTap {
    ctl: Arc<Ctl>,
    emits: Consumer<u64>,
    samples: Consumer<f32>,
    marks: Consumer<Mark>,
}

impl ProbeTap {
    /// The switch for the probe mode of this tap's pipe.
    pub fn switch(&self) -> ProbeSwitch {
        ProbeSwitch {
            ctl: self.ctl.clone(),
        }
    }

    /// Empties the rings (what an earlier probe left).
    pub fn clear(&mut self) {
        while self.emits.pop().is_ok() {}
        while self.marks.pop().is_ok() {}
        let n = self.samples.slots();
        if let Ok(c) = self.samples.read_chunk(n) {
            c.commit_all();
        }
    }

    /// The next burst emitted: host time of its first captured sample.
    pub fn pop_emit(&mut self) -> Option<u64> {
        self.emits.pop().ok()
    }

    /// The next recorded callback: its mark, with its samples appended to `out`. None until the
    /// callback's samples and mark are both in (samples are pushed first).
    pub fn pop_block(&mut self, out: &mut Vec<f32>) -> Option<Mark> {
        let m = *self.marks.peek().ok()?;
        let n = m.frames as usize;
        if self.samples.slots() < n {
            return None;
        }
        let _ = self.marks.pop();
        if let Ok(c) = self.samples.read_chunk(n) {
            let (a, b) = c.as_slices();
            out.extend_from_slice(a);
            out.extend_from_slice(b);
            c.commit_all();
        }
        Some(m)
    }

    /// Render underruns since the pipe was made.
    pub fn render_underruns(&self) -> u64 {
        self.ctl.render_underruns.load(Ordering::Relaxed)
    }

    /// The playout's jitter target as its last fill left it.
    pub fn jitter_target_ms(&self) -> u32 {
        self.ctl.jitter_target_ms.load(Ordering::Relaxed)
    }

    /// Render callbacks the tap had no room for.
    pub fn drops(&self) -> u64 {
        self.ctl.probe_drops.load(Ordering::Relaxed)
    }

    pub fn latency(&self) -> DeviceLatency {
        DeviceLatency {
            input_ns: self.ctl.input_ns.load(Ordering::Relaxed),
            output_ns: self.ctl.output_ns.load(Ordering::Relaxed),
            io_buffer_ns: self.ctl.io_buffer_ns.load(Ordering::Relaxed),
        }
    }
}

/// Probe mode on the device ends: atomics only, any thread.
#[derive(Clone)]
pub struct ProbeSwitch {
    ctl: Arc<Ctl>,
}

impl ProbeSwitch {
    /// Probe mode on: the capture is replaced by the probe from its next callback (a new
    /// generation starts the probe over) and the render output is recorded. Returns the generation.
    pub fn arm(&self) -> u32 {
        let g = self
            .ctl
            .probe_gen
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        self.ctl.probe_rec.store(true, Ordering::Release);
        self.ctl.probe_on.store(true, Ordering::Release);
        g
    }

    /// The capture end has generated `generation` (so every later uplink frame is the probe).
    pub fn generating(&self, generation: u32) -> bool {
        self.ctl.probe_on.load(Ordering::Acquire)
            && self.ctl.probe_ack.load(Ordering::Acquire) == generation
    }

    /// Stops recording the output (the capture stays the probe until [`ProbeSwitch::release`]).
    pub fn stop_recording(&self) {
        self.ctl.probe_rec.store(false, Ordering::Release);
    }

    /// The mic back on the capture, unless a newer probe has started since `generation`.
    pub fn release(&self, generation: u32) {
        if self.ctl.probe_gen.load(Ordering::Acquire) == generation {
            self.ctl.probe_on.store(false, Ordering::Release);
            self.ctl.probe_rec.store(false, Ordering::Release);
        }
    }

    /// Probe mode is on (the capture is the probe).
    pub fn is_on(&self) -> bool {
        self.ctl.probe_on.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{AudioPipe, CapturedFrame, FRAME, JitterConfig};
    use super::*;

    const T0: u64 = 1_000_000_000;

    /// Pushes `seconds` of a constant `level` "mic" in 240-sample callbacks from `t0`; the frames.
    fn capture(
        c: &mut super::super::CaptureEnd,
        pipe: &mut AudioPipe,
        t0: u64,
        seconds: f64,
        level: f32,
    ) -> Vec<CapturedFrame> {
        let mic = [level; 240];
        let n = (seconds * f64::from(RATE)) as u64 / 240;
        let mut out = Vec::new();
        for k in 0..n {
            c.push(&mic, t0 + samples_ns(k * 240));
            while let Some(f) = pipe.take_frame() {
                out.push(f);
            }
        }
        out
    }

    #[test]
    fn probe_replaces_the_capture_and_never_mixes_the_mic() {
        let (mut pipe, mut cap, _render, mut tap) = AudioPipe::with_tap(JitterConfig::WIRED);
        let sw = tap.switch();
        // The mic at 0.5 is louder than any probe sample (-12 dBFS burst on a -45 dBFS bed).
        let mic = capture(&mut cap, &mut pipe, T0, 0.1, 0.5);
        assert!(
            mic.iter()
                .all(|f| !f.probe && f.pcm.iter().all(|&x| x == 0.5))
        );

        let g = sw.arm();
        assert!(!sw.generating(g), "acknowledged before a capture callback");
        let t1 = T0 + 1_000_000_000;
        let frames = capture(&mut cap, &mut pipe, t1, 3.0, 0.5);
        assert!(sw.generating(g));
        assert!(frames.len() >= 290);
        for f in &frames {
            assert!(f.probe, "a probe-mode frame not marked");
            assert!(f.pcm.iter().all(|x| x.abs() < 0.3), "mic in a probe frame");
        }
        // Bursts at 500 ms and 2500 ms after the first probe sample, to the sample.
        let emits: Vec<u64> = std::iter::from_fn(|| tap.pop_emit()).collect();
        assert_eq!(emits, vec![t1 + 500_000_000, t1 + 2_500_000_000]);
        // A burst is in the frames where it was emitted: 40 ms from frame 50 on are loud.
        let loud = |f: &CapturedFrame| f.pcm.iter().any(|x| x.abs() > 0.1);
        assert!(!loud(&frames[49]) && loud(&frames[50]) && loud(&frames[53]) && !loud(&frames[54]));

        // Probe mode off: mic frames again.
        sw.release(g);
        let after = capture(&mut cap, &mut pipe, t1 + 3_000_000_000, 0.1, 0.5);
        assert!(after.iter().all(|f| !f.probe));
        assert!(after.iter().all(|f| f.pcm.iter().all(|&x| x == 0.5)));
        // A frame straddling the switch (half mic, half probe) is not a probe frame.
        sw.arm();
        cap.push(&[0.5; 240], 0);
        sw.release(g + 1);
        cap.push(&[0.5; 240], 0);
        let g = sw.arm();
        cap.push(&[0.5; 240], 0);
        cap.push(&[0.5; 240], 0);
        let mixed = pipe.take_frame().unwrap();
        assert!(!mixed.probe);
        assert!(pipe.take_frame().unwrap().probe);
        sw.release(g);

        // The uplink's rule: probe frames only in probe mode, mic frames only outside it.
        let (up, _play) = pipe.split();
        assert!(up.sendable(&after[1]) && !up.sendable(&frames[0]));
        let g2 = sw.arm();
        assert!(!up.sendable(&after[1]) && up.sendable(&frames[0]));
        // A stale release (an older generation) leaves the newer probe on.
        sw.release(g);
        assert!(sw.is_on());
        sw.release(g2);
        assert!(!sw.is_on());
    }

    #[test]
    fn a_new_probe_starts_over() {
        let (mut pipe, mut cap, _render, mut tap) = AudioPipe::with_tap(JitterConfig::WIRED);
        let sw = tap.switch();
        sw.arm();
        capture(&mut cap, &mut pipe, T0, 1.0, 0.0);
        assert_eq!(tap.pop_emit(), Some(T0 + 500_000_000));
        sw.arm();
        let t1 = T0 + 1_000_000_000;
        capture(&mut cap, &mut pipe, t1, 1.0, 0.0);
        assert_eq!(tap.pop_emit(), Some(t1 + 500_000_000));
        assert_eq!(tap.pop_emit(), None);
    }

    #[test]
    fn render_tap_records_mono_with_host_times() {
        let (_pipe, _cap, mut render, mut tap) = AudioPipe::with_tap(JitterConfig::WIRED);
        let sw = tap.switch();
        let mut lr = [0.25f32; 2 * 240];
        render.pull(&mut lr, T0);
        let mut got = Vec::new();
        assert_eq!(tap.pop_block(&mut got), None, "recorded outside probe mode");
        sw.arm();
        render.pull(&mut lr, T0 + 5_000_000);
        render.pull(&mut lr, T0 + 10_000_000);
        let m = tap.pop_block(&mut got).unwrap();
        assert_eq!((m.host_ns, m.frames), (T0 + 5_000_000, 240));
        assert_eq!(tap.pop_block(&mut got).unwrap().host_ns, T0 + 10_000_000);
        assert_eq!(got.len(), 2 * 240);
        sw.stop_recording();
        render.pull(&mut lr, T0 + 15_000_000);
        assert_eq!(tap.pop_block(&mut got), None);
        assert_eq!(tap.drops(), 0);
        // The frame size is the uplink's.
        assert_eq!(FRAME, 480);
    }
}
