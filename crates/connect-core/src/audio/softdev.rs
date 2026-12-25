//! A software audio device for tests and tools without sound hardware. Each IO cycle feeds the
//! capture end from a source and records what the render end gave it, with the host time of the
//! cycle. Two modes:
//!
//! - [`SoftDevice::start`]: a real-time thread runs a cycle every `period_frames` on absolute
//!   deadlines, as a device's IO thread would.
//! - [`SoftDevice::lockstep`]: the caller runs one cycle at a time with [`SoftDevice::step`];
//!   the device clock advances one period per step, never the wall clock (deterministic tests).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::{CaptureEnd, RATE, RenderEnd, host_ns, samples_ns};

/// Spin the last 300 us before each deadline (as the test client's talker).
const SPIN_US: u64 = 300;

/// The capture source: fills one period of mono samples.
pub type Source = Box<dyn FnMut(&mut [f32]) + Send>;

/// What a stopped [`SoftDevice`] gives back.
pub struct SoftRecording {
    pub capture: CaptureEnd,
    pub render: RenderEnd,
    pub period_frames: u32,
    /// Everything rendered, interleaved stereo, in order.
    pub rendered: Vec<f32>,
    /// Host time ([`host_ns`]) of each cycle's first rendered sample; cycle `k` rendered
    /// `rendered[2 * k * period_frames..]`. Its capture's first sample was one period earlier.
    pub callbacks: Vec<u64>,
}

/// The device's state; one [`Cycles::run`] is one IO cycle.
struct Cycles {
    capture: CaptureEnd,
    render: RenderEnd,
    source: Source,
    period_frames: u32,
    mic: Vec<f32>,
    out: Vec<f32>,
    rendered: Vec<f32>,
    callbacks: Vec<u64>,
    /// Host time of cycle 0.
    base: u64,
    /// Cycles run.
    k: u64,
}

impl Cycles {
    fn new(capture: CaptureEnd, render: RenderEnd, period_frames: u32, source: Source) -> Self {
        assert!(period_frames > 0, "period_frames must be positive");
        let n = period_frames as usize;
        Self {
            capture,
            render,
            source,
            period_frames,
            mic: vec![0.0; n],
            out: vec![0.0; 2 * n],
            rendered: Vec::with_capacity(2 * RATE as usize * 60),
            callbacks: Vec::with_capacity(RATE as usize * 60 / n + 1),
            base: host_ns(Instant::now()),
            k: 0,
        }
    }

    /// Device time of cycle `k` from cycle 0, exact in samples.
    fn at_ns(&self, k: u64) -> u64 {
        samples_ns(k * u64::from(self.period_frames))
    }

    fn run(&mut self) {
        let cycle_ns = self.base + self.at_ns(self.k);
        let period_ns = samples_ns(u64::from(self.period_frames));
        (self.source)(&mut self.mic);
        self.capture
            .push(&self.mic, cycle_ns.saturating_sub(period_ns));
        self.render.pull(&mut self.out, cycle_ns);
        self.rendered.extend_from_slice(&self.out);
        self.callbacks.push(cycle_ns);
        self.k += 1;
    }

    fn finish(self) -> SoftRecording {
        SoftRecording {
            capture: self.capture,
            render: self.render,
            period_frames: self.period_frames,
            rendered: self.rendered,
            callbacks: self.callbacks,
        }
    }
}

pub struct SoftDevice {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<SoftRecording>>,
    lockstep: Option<Cycles>,
}

impl SoftDevice {
    /// Starts the device thread (`cc-softdev`, real-time). Each cycle `k` at `t0 + k * period`:
    /// `source` fills `period_frames` mono samples for the capture end (first sample one period
    /// before the cycle), then the render end fills `period_frames` stereo frames (first sample at
    /// the cycle).
    pub fn start(
        capture: CaptureEnd,
        render: RenderEnd,
        period_frames: u32,
        source: Source,
    ) -> SoftDevice {
        let mut cycles = Cycles::new(capture, render, period_frames, source);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_dev = stop.clone();
        let handle = std::thread::Builder::new()
            .name("cc-softdev".into())
            .spawn(move || {
                connect_rt::hires_process();
                let _ = connect_rt::realtime_thread();
                let t0 = Instant::now();
                cycles.base = host_ns(t0);
                while !stop_dev.load(Ordering::Acquire) {
                    // Absolute deadlines: cycle k at sample k * period.
                    let at = cycles.at_ns(cycles.k);
                    connect_rt::sleep_until(t0 + Duration::from_nanos(at), SPIN_US);
                    cycles.run();
                }
                cycles.finish()
            })
            .expect("spawn cc-softdev");
        SoftDevice {
            stop,
            handle: Some(handle),
            lockstep: None,
        }
    }

    /// A device the caller clocks: nothing runs until [`SoftDevice::step`].
    pub fn lockstep(
        capture: CaptureEnd,
        render: RenderEnd,
        period_frames: u32,
        source: Source,
    ) -> SoftDevice {
        SoftDevice {
            stop: Arc::new(AtomicBool::new(true)),
            handle: None,
            lockstep: Some(Cycles::new(capture, render, period_frames, source)),
        }
    }

    /// Lockstep only: runs one IO cycle on the calling thread.
    pub fn step(&mut self) {
        self.lockstep
            .as_mut()
            .expect("step needs a lockstep SoftDevice")
            .run();
    }

    /// Lockstep only: the device clock in frames (the first frame of the next cycle).
    pub fn clock_frames(&self) -> u64 {
        let c = self
            .lockstep
            .as_ref()
            .expect("clock_frames needs a lockstep SoftDevice");
        c.k * u64::from(c.period_frames)
    }

    /// Stops (after the cycle in progress) and returns the ends and the recording.
    pub fn stop(mut self) -> SoftRecording {
        if let Some(c) = self.lockstep.take() {
            return c.finish();
        }
        self.stop.store(true, Ordering::Release);
        self.handle
            .take()
            .expect("running")
            .join()
            .expect("cc-softdev panicked")
    }
}

impl Drop for SoftDevice {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
