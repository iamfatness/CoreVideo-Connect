//! A software audio device for tests and tools without sound hardware: one real-time thread runs
//! an IO cycle every `period_frames` on absolute deadlines (as a device's IO thread would), feeds
//! the capture end from a source and records everything the render end gave it, with the host
//! time of every cycle.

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

pub struct SoftDevice {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<SoftRecording>>,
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
        mut source: Source,
    ) -> SoftDevice {
        assert!(period_frames > 0, "period_frames must be positive");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_dev = stop.clone();
        let handle = std::thread::Builder::new()
            .name("cc-softdev".into())
            .spawn(move || {
                connect_rt::hires_process();
                let _ = connect_rt::realtime_thread();
                let (mut capture, mut render) = (capture, render);
                let n = period_frames as usize;
                let period_ns = samples_ns(u64::from(period_frames));
                let mut mic = vec![0.0f32; n];
                let mut out = vec![0.0f32; 2 * n];
                let mut rendered = Vec::with_capacity(2 * RATE as usize * 60);
                let mut callbacks = Vec::with_capacity(RATE as usize * 60 / n + 1);
                let t0 = Instant::now();
                let base = host_ns(t0);
                let mut k: u64 = 0;
                while !stop_dev.load(Ordering::Acquire) {
                    // Absolute deadlines, exact in samples: cycle k at sample k * n.
                    let at = samples_ns(k * u64::from(period_frames));
                    connect_rt::sleep_until(t0 + Duration::from_nanos(at), SPIN_US);
                    let cycle_ns = base + at;
                    source(&mut mic);
                    capture.push(&mic, cycle_ns.saturating_sub(period_ns));
                    render.pull(&mut out, cycle_ns);
                    rendered.extend_from_slice(&out);
                    callbacks.push(cycle_ns);
                    k += 1;
                }
                SoftRecording {
                    capture,
                    render,
                    period_frames,
                    rendered,
                    callbacks,
                }
            })
            .expect("spawn cc-softdev");
        SoftDevice {
            stop,
            handle: Some(handle),
        }
    }

    /// Stops after the cycle in progress and returns the ends and the recording.
    pub fn stop(mut self) -> SoftRecording {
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
