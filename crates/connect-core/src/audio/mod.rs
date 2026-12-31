//! The client audio path (plan Task 1; spec section 6).
//!
//! ```text
//!  device IO thread (C callbacks)          core threads
//!  ------------------------------          ------------
//!  cc_audio_capture -> CaptureEnd --[capture ring: 20 x 10 ms mono frames]--> AudioPipe::take_frame
//!                        |  unparks the uplink thread per 480 samples               (cc-uplink: encode)
//!                        +--[sidetone ring: 20 ms mono, headset routes only]--+
//!                                                                             v
//!  cc_audio_render  <- RenderEnd <--[render ring: 200 ms stereo PCM]-- Playout::fill (cc-playout)
//!                        |  silence on underrun (counted), adds sidetone      ^  Jitter -> DownDecoder
//!                        +- unparks the playout thread                        |  -> Tones -> EarFold
//! ```
//!
//! The IO callbacks never allocate, lock, log or call out: they copy to and from `rtrb` rings,
//! read atomics and unpark a thread. Everything else (decode, concealment, tones, ear fold) runs on
//! the core's playout thread, which owns the [`AudioPipe`].
//!
//! Buffering on the downlink: the jitter buffer holds `target_ms` of packets (primed to it at the
//! start of a stream; +10 ms per underrun, -10 ms after 2 s without one by dropping a quiet frame,
//! within [`JitterConfig`]), and the playout keeps one device period (at least 5 ms) of PCM in the
//! render ring, so a frame plays about `target_ms + 5 ms` after it arrives at the iPhone's 5 ms IO
//! buffer: the "client jitter + render alignment" of the plan's latency budget.

mod codec;
mod ear;
pub mod ffi;
mod jitter;
mod playout;
mod softdev;
mod tap;
mod tones;

use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::Thread;
use std::time::{Duration, Instant};

use rtrb::{Consumer, Producer, RingBuffer};

pub use codec::{DownDecoder, EncoderSettings, UpEncoder};
pub use ear::{Ear, EarFold};
pub use ffi::{
    CC_ROUTE_BLUETOOTH, CC_ROUTE_HEADSET, CC_ROUTE_SPEAKER, CcAudio, cc_audio_capture,
    cc_audio_render, cc_audio_set_latency, cc_audio_set_route,
};
pub use jitter::{Jitter, JitterConfig, Pop, QUIET_DBFS};
pub use playout::Playout;
pub use softdev::{PortDevice, SoftDevice, SoftRecording, Source};
pub use tap::{Mark, PROBE_QUIET_DBFS, ProbeSwitch, ProbeTap};
pub use tones::Tones;

/// Sample rate of every Connect stream (Opus 48 kHz).
pub const RATE: u32 = 48_000;
/// One 10 ms frame at [`RATE`].
pub const FRAME: usize = 480;

/// Capture ring: 200 ms of uplink frames.
const CAPTURE_FRAMES: usize = 20;
/// Render ring: 200 ms of stereo PCM.
const RENDER_SAMPLES: usize = 2 * 20 * FRAME;
/// Sidetone ring: one largest callback plus 10 ms of mono PCM (render keeps at most one callback
/// queued, so this never adds delay; it only lets a 4096-frame capture through whole).
const SIDETONE_SAMPLES: usize = ffi::CC_MAX_FRAMES as usize + FRAME;
/// Window over which the render end tracks its largest callback (about 1 s).
const PERIOD_WINDOW_FRAMES: u32 = RATE;

/// The core's host clock in nanoseconds: the device IO callbacks' `first_sample_host_ns`, the
/// pings' send times (the node clock's mapping) and the probe's capture and render times are all
/// on it. On Apple it is the Mach host clock in ns (`CLOCK_UPTIME_RAW`, `connect_rt::mach_host_ns`),
/// so an IO cycle's `AudioTimeStamp.mHostTime` scaled to ns (ConnectKit's `cc_host_ns`) is already on
/// it: Rust's `Instant` there is the same clock, and the base is read next to the epoch instant. Elsewhere it counts from the epoch (the first audio object made in this process); the
/// software device and tests stamp callbacks with it.
pub fn host_ns(t: Instant) -> u64 {
    let (at, base) = epoch();
    base + t.saturating_duration_since(at).as_nanos() as u64
}

/// The instant of a [`host_ns`] value (the epoch for a value before it).
pub fn host_instant(ns: u64) -> Instant {
    let (at, base) = epoch();
    at + Duration::from_nanos(ns.saturating_sub(base))
}

/// The epoch instant and its host-clock value (the Mach host clock on Apple, else 0).
fn epoch() -> (Instant, u64) {
    static EPOCH: OnceLock<(Instant, u64)> = OnceLock::new();
    *EPOCH.get_or_init(|| {
        let at = Instant::now();
        (at, connect_rt::mach_host_ns().unwrap_or(0))
    })
}

/// Linear sidetone gain for a level in dB (None or non-finite = off; at most 0 dB).
fn sidetone_gain(db: Option<f32>) -> f32 {
    match db {
        Some(db) if db.is_finite() => 10f32.powf(db.min(0.0) / 20.0),
        _ => 0.0,
    }
}

/// Nanoseconds of `samples` at [`RATE`].
pub(crate) fn samples_ns(samples: u64) -> u64 {
    samples * 1_000_000_000 / u64::from(RATE)
}

/// One 10 ms uplink frame and the host time of its first sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CapturedFrame {
    pub pcm: [f32; FRAME],
    pub host_ns: u64,
    /// Every sample is the probe (probe mode, Task 12); false when any is the mic. The uplink
    /// sends a frame only when this matches probe mode now: the mic never goes out in probe mode
    /// and the probe never outside it.
    pub probe: bool,
}

/// The device's reported latencies (`cc_audio_set_latency`), in nanoseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeviceLatency {
    pub input_ns: u32,
    pub output_ns: u32,
    pub io_buffer_ns: u32,
}

/// Counters of the audio path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioStats {
    /// Render callbacks that found less PCM than they needed after playback began (the rest was
    /// silence).
    pub render_underruns: u64,
    /// Uplink frames dropped because the uplink thread fell 200 ms behind.
    pub capture_overruns: u64,
    /// IO calls refused (null pointer, frame count outside 1..=4096) or that faulted; each wrote
    /// silence.
    pub faults: u64,
    pub jitter_target_ms: u32,
    pub jitter_underruns: u64,
    /// Packets that arrived after their frame had played (dropped).
    pub jitter_late: u64,
}

/// A thread the IO callbacks may wake. The handle is swapped in and out without a lock; handles
/// swapped out are kept until the last end of the pipe is gone, so an IO callback that loaded one
/// never wakes a freed handle.
struct Wake {
    current: AtomicPtr<Thread>,
    // Boxed: an IO callback may still hold a retired handle's address, so it must not move.
    #[allow(clippy::vec_box)]
    retired: Mutex<Vec<Box<Thread>>>,
}

impl Wake {
    fn new() -> Self {
        Self {
            current: AtomicPtr::new(std::ptr::null_mut()),
            retired: Mutex::new(Vec::new()),
        }
    }

    /// Not called from an IO callback (takes a lock, allocates).
    fn set(&self, t: Option<Thread>) {
        let new = t.map_or(std::ptr::null_mut(), |t| Box::into_raw(Box::new(t)));
        let old = self.current.swap(new, Ordering::AcqRel);
        if !old.is_null() {
            // SAFETY: `old` came from `Box::into_raw` in an earlier `set` and was swapped out just
            // now, so this is its only owner.
            let old = unsafe { Box::from_raw(old) };
            self.retired
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(old);
        }
    }

    /// Wait-free; called from the IO callbacks.
    fn wake(&self) {
        let t = self.current.load(Ordering::Acquire);
        if !t.is_null() {
            // SAFETY: a handle stored in `current` is freed only in `Drop`, after every end of
            // the pipe (and so every IO callback) is gone; one swapped out lives in `retired`.
            unsafe { (*t).unpark() };
        }
    }
}

impl Drop for Wake {
    fn drop(&mut self) {
        let t = *self.current.get_mut();
        if !t.is_null() {
            // SAFETY: the last owner; from `Box::into_raw` in `set`.
            drop(unsafe { Box::from_raw(t) });
        }
    }
}

/// State shared by the pipe and its two device ends: atomics only on the IO side.
pub(crate) struct Ctl {
    route: AtomicU32,
    ear: AtomicU32,
    /// Linear sidetone gain as `f32` bits; 0 = off.
    sidetone: AtomicU32,
    input_ns: AtomicU32,
    output_ns: AtomicU32,
    io_buffer_ns: AtomicU32,
    render_underruns: AtomicU64,
    capture_overruns: AtomicU64,
    faults: AtomicU64,
    /// Largest render callback seen (frames); the playout keeps at least this much in the ring.
    period_frames: AtomicU32,
    /// Set by [`AudioPipe::reset`]; the render end empties its ring on its next callback.
    flush_render: AtomicBool,
    last_capture_ns: AtomicU64,
    last_render_ns: AtomicU64,
    uplink: Wake,
    playout: Wake,
    /// Probe mode (Task 12): the capture is the probe while on.
    probe_on: AtomicBool,
    /// The render output goes to the probe tap while on.
    probe_rec: AtomicBool,
    /// Bumped by every probe start; the capture end restarts the probe on a new one.
    probe_gen: AtomicU32,
    /// The generation the capture end is generating.
    probe_ack: AtomicU32,
    /// Render callbacks the probe tap had no room for.
    probe_drops: AtomicU64,
    /// The playout's jitter target after its last fill.
    jitter_target_ms: AtomicU32,
}

impl Ctl {
    fn new() -> Self {
        Self {
            route: AtomicU32::new(CC_ROUTE_SPEAKER),
            ear: AtomicU32::new(Ear::Both as u32),
            sidetone: AtomicU32::new(0f32.to_bits()),
            input_ns: AtomicU32::new(0),
            output_ns: AtomicU32::new(0),
            io_buffer_ns: AtomicU32::new(0),
            render_underruns: AtomicU64::new(0),
            capture_overruns: AtomicU64::new(0),
            faults: AtomicU64::new(0),
            period_frames: AtomicU32::new(0),
            flush_render: AtomicBool::new(false),
            last_capture_ns: AtomicU64::new(0),
            last_render_ns: AtomicU64::new(0),
            uplink: Wake::new(),
            playout: Wake::new(),
            probe_on: AtomicBool::new(false),
            probe_rec: AtomicBool::new(false),
            probe_gen: AtomicU32::new(0),
            probe_ack: AtomicU32::new(0),
            probe_drops: AtomicU64::new(0),
            jitter_target_ms: AtomicU32::new(0),
        }
    }

    pub(crate) fn fault(&self) {
        self.faults.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn set_route(&self, route: u32) {
        let route = match route {
            CC_ROUTE_HEADSET | CC_ROUTE_SPEAKER | CC_ROUTE_BLUETOOTH => route,
            // Unknown: the speaker, which never gets sidetone.
            _ => CC_ROUTE_SPEAKER,
        };
        self.route.store(route, Ordering::Relaxed);
    }

    pub(crate) fn set_latency(&self, input_ns: u32, output_ns: u32, io_buffer_ns: u32) {
        self.input_ns.store(input_ns, Ordering::Relaxed);
        self.output_ns.store(output_ns, Ordering::Relaxed);
        self.io_buffer_ns.store(io_buffer_ns, Ordering::Relaxed);
    }

    fn sidetone_gain(&self) -> f32 {
        if self.route.load(Ordering::Relaxed) != CC_ROUTE_HEADSET {
            return 0.0;
        }
        f32::from_bits(self.sidetone.load(Ordering::Relaxed))
    }
}

/// The capture end, called from the device's input callback.
pub struct CaptureEnd {
    ctl: Arc<Ctl>,
    frames: Producer<CapturedFrame>,
    sidetone: Producer<f32>,
    stage: CapturedFrame,
    staged: usize,
    probe: tap::ProbeGen,
}

impl CaptureEnd {
    /// Takes `mono` (any length) whose first sample was captured at `first_sample_host_ns`.
    /// Every 480 samples become one [`CapturedFrame`] for the uplink thread, which is unparked.
    /// On a headset route with sidetone on, the samples also go to the render end at the
    /// sidetone gain. In probe mode the probe replaces `mono` (the mic never reaches a frame) and
    /// there is no sidetone. Wait-free and allocation-free.
    pub fn push(&mut self, mono: &[f32], first_sample_host_ns: u64) {
        self.ctl
            .last_capture_ns
            .store(first_sample_host_ns, Ordering::Relaxed);
        if self.ctl.probe_on.load(Ordering::Acquire) {
            let g = self.ctl.probe_gen.load(Ordering::Acquire);
            if g != self.probe.generation {
                self.probe.restart(g);
                self.ctl.probe_ack.store(g, Ordering::Release);
            }
            // The scratch is moved out while its blocks are pushed (a boxed slice: no allocation).
            let mut scratch = std::mem::take(&mut self.probe.scratch);
            let mut i = 0;
            while i < mono.len() {
                let n = (mono.len() - i).min(scratch.len());
                let at = first_sample_host_ns + samples_ns(i as u64);
                self.probe.fill(&mut scratch[..n], at);
                self.frame_out(&scratch[..n], at, true);
                i += n;
            }
            self.probe.scratch = scratch;
            return;
        }
        let g = self.ctl.sidetone_gain();
        if g > 0.0 {
            for &x in mono {
                if self.sidetone.push(x * g).is_err() {
                    break;
                }
            }
        }
        self.frame_out(mono, first_sample_host_ns, false);
    }

    /// `mono` (the probe when `probe`) into 10 ms uplink frames.
    fn frame_out(&mut self, mono: &[f32], first_sample_host_ns: u64, probe: bool) {
        let mut i = 0;
        while i < mono.len() {
            if self.staged == 0 {
                self.stage.host_ns = first_sample_host_ns + samples_ns(i as u64);
                self.stage.probe = probe;
            } else {
                self.stage.probe &= probe;
            }
            let n = (FRAME - self.staged).min(mono.len() - i);
            self.stage.pcm[self.staged..self.staged + n].copy_from_slice(&mono[i..i + n]);
            self.staged += n;
            i += n;
            if self.staged == FRAME {
                self.staged = 0;
                if self.frames.push(self.stage).is_err() {
                    self.ctl.capture_overruns.fetch_add(1, Ordering::Relaxed);
                }
                self.ctl.uplink.wake();
            }
        }
    }
}

/// The render end, called from the device's output callback.
pub struct RenderEnd {
    ctl: Arc<Ctl>,
    ring: Consumer<f32>,
    sidetone: Consumer<f32>,
    /// Playback has begun since the last reset (underruns count only after it).
    playing: bool,
    /// Largest callback in the current and the previous ~1 s window: the published period is
    /// their max, so one large callback (a route change, a stall) deepens the ring for 1-2 s,
    /// not for the session.
    period_cur: u32,
    period_prev: u32,
    window_frames: u32,
    tap: tap::TapIn,
}

impl RenderEnd {
    /// Fills interleaved stereo `lr` (any even length) whose first sample plays at
    /// `first_sample_host_ns`: PCM from the render ring, silence for what is missing (an
    /// underrun, counted once playback has begun), plus sidetone on headset routes. Unparks the
    /// playout thread. Wait-free and allocation-free.
    pub fn pull(&mut self, lr: &mut [f32], first_sample_host_ns: u64) {
        let ctl = &*self.ctl;
        ctl.last_render_ns
            .store(first_sample_host_ns, Ordering::Relaxed);
        let lr_len = lr.len() & !1;
        let (lr, odd) = lr.split_at_mut(lr_len);
        odd.fill(0.0);
        let frames = lr_len / 2;
        self.period_cur = self.period_cur.max(frames as u32);
        self.window_frames = self.window_frames.saturating_add(frames as u32);
        if self.window_frames >= PERIOD_WINDOW_FRAMES {
            self.period_prev = self.period_cur;
            self.period_cur = 0;
            self.window_frames = 0;
        }
        ctl.period_frames.store(
            self.period_prev.max(self.period_cur).max(frames as u32),
            Ordering::Relaxed,
        );

        if ctl.flush_render.swap(false, Ordering::AcqRel) {
            let n = self.ring.slots();
            if let Ok(c) = self.ring.read_chunk(n) {
                c.commit_all();
            }
            self.playing = false;
        }
        let (got, rest) = self.ring.pop_partial_slice(lr);
        let got = got.len();
        rest.fill(0.0);
        if got > 0 {
            self.playing = true;
        }
        if got < lr_len && self.playing {
            ctl.render_underruns.fetch_add(1, Ordering::Relaxed);
        }

        // Sidetone: at most one callback's worth stays queued, so it never lags.
        let queued = self.sidetone.slots();
        let headset = ctl.route.load(Ordering::Relaxed) == CC_ROUTE_HEADSET;
        let keep = if headset { queued.min(frames) } else { 0 };
        if let Ok(c) = self.sidetone.read_chunk(queued - keep) {
            c.commit_all();
        }
        if keep > 0 {
            let ear = Ear::from_u32(ctl.ear.load(Ordering::Relaxed));
            let (gl, gr) = match ear {
                Ear::Both => (1.0, 1.0),
                Ear::Left => (1.0, 0.0),
                Ear::Right => (0.0, 1.0),
            };
            if let Ok(c) = self.sidetone.read_chunk(keep) {
                let (a, b) = c.as_slices();
                for (frame, &s) in lr.as_chunks_mut::<2>().0.iter_mut().zip(a.iter().chain(b)) {
                    frame[0] += s * gl;
                    frame[1] += s * gr;
                }
                c.commit_all();
            }
        }
        if ctl.probe_rec.load(Ordering::Acquire) {
            self.tap.push(ctl, lr, first_sample_host_ns);
        }
        ctl.playout.wake();
    }
}

/// The core's side of the audio path: uplink frames out, downlink packets in, PCM to the render
/// ring. Owned by the client for its whole life and moved into each session (plan decision 16);
/// the device ends ([`CaptureEnd`], [`RenderEnd`], wrapped in a [`CcAudio`]) never change.
pub struct AudioPipe {
    ctl: Arc<Ctl>,
    frames: Consumer<CapturedFrame>,
    render: Producer<f32>,
    playout: Playout,
}

impl AudioPipe {
    /// A pipe and its two device ends; the jitter buffer starts at `cfg.min_ms`.
    pub fn new(cfg: JitterConfig) -> (AudioPipe, CaptureEnd, RenderEnd) {
        let (pipe, capture, render, _) = Self::with_tap(cfg);
        (pipe, capture, render)
    }

    /// [`AudioPipe::new`] and the pipe's probe tap (Task 12).
    pub fn with_tap(cfg: JitterConfig) -> (AudioPipe, CaptureEnd, RenderEnd, ProbeTap) {
        let _ = epoch();
        let ctl = Arc::new(Ctl::new());
        let (gen_, tap_in, probe_tap) = tap::probe_parts(ctl.clone());
        let (frames_tx, frames_rx) = RingBuffer::new(CAPTURE_FRAMES);
        let (render_tx, render_rx) = RingBuffer::new(RENDER_SAMPLES);
        let (side_tx, side_rx) = RingBuffer::new(SIDETONE_SAMPLES);
        let pipe = AudioPipe {
            ctl: ctl.clone(),
            frames: frames_rx,
            render: render_tx,
            playout: Playout::new(ctl.clone(), cfg),
        };
        let capture = CaptureEnd {
            ctl: ctl.clone(),
            frames: frames_tx,
            sidetone: side_tx,
            stage: CapturedFrame {
                pcm: [0.0; FRAME],
                host_ns: 0,
                probe: false,
            },
            staged: 0,
            probe: gen_,
        };
        let render = RenderEnd {
            ctl,
            ring: render_rx,
            sidetone: side_rx,
            playing: false,
            period_cur: 0,
            period_prev: 0,
            window_frames: 0,
            tap: tap_in,
        };
        (pipe, capture, render, probe_tap)
    }

    /// The next 10 ms uplink frame, if one is complete.
    pub fn take_frame(&mut self) -> Option<CapturedFrame> {
        self.frames.pop().ok()
    }

    /// A downlink RTP packet (the node's 10 ms stereo Opus frames; an empty payload is padding).
    pub fn push_packet(&mut self, seq: u16, rtp_ts: u32, payload: &[u8]) {
        self.playout.jitter_mut().push(seq, rtp_ts, payload);
    }

    /// Keeps the render ring filled (the playout thread calls it whenever it wakes).
    pub fn fill(&mut self) {
        self.playout.fill(&mut self.render);
    }

    /// Jitter floor and ceiling (wired vs Wi-Fi/cellular/Bluetooth). The target moves into the
    /// new range at once; a stream primes to the new floor at its next start.
    pub fn set_jitter(&mut self, cfg: JitterConfig) {
        self.playout.jitter_mut().set_config(cfg);
    }

    /// Between sessions: empties the capture and render rings and the jitter buffer (back to
    /// `min_ms`), resets the decoder and stops the tones. Ear, sidetone, route and the registered
    /// threads stay.
    pub fn reset(&mut self) {
        while self.frames.pop().is_ok() {}
        self.ctl.flush_render.store(true, Ordering::Release);
        self.playout.reset();
    }

    /// The Comms ear: Left or Right fold the whole output (mix, tones, sidetone) into that ear.
    pub fn set_ear(&mut self, ear: Ear) {
        self.ctl.ear.store(ear as u32, Ordering::Relaxed);
        self.playout.set_ear(ear);
    }

    /// Sidetone level in dB (None or non-finite = off; at most 0 dB). Heard on headset routes only.
    pub fn set_sidetone_db(&mut self, db: Option<f32>) {
        self.ctl
            .sidetone
            .store(sidetone_gain(db).to_bits(), Ordering::Relaxed);
    }

    /// Incoming-call ring on or off (an on ring finishes its current burst when turned off).
    /// Tones are mixed into decoded downlink frames, so they sound only once the downlink has
    /// primed (the node streams continuously while a session is live).
    pub fn ring(&mut self, on: bool) {
        self.playout.tones_mut().ring(on);
    }

    /// One call-signal tone (needs a primed downlink, as [`AudioPipe::ring`]).
    pub fn signal(&mut self) {
        self.playout.tones_mut().signal();
    }

    /// The thread the capture end unparks per 480 samples (None: nobody).
    pub fn register_uplink(&mut self, t: Option<Thread>) {
        self.ctl.uplink.set(t);
    }

    /// The thread the render end unparks after every callback (None: nobody).
    pub fn register_playout(&mut self, t: Option<Thread>) {
        self.ctl.playout.set(t);
    }

    pub fn stats(&self) -> AudioStats {
        let j = self.playout.jitter();
        AudioStats {
            render_underruns: self.ctl.render_underruns.load(Ordering::Relaxed),
            capture_overruns: self.ctl.capture_overruns.load(Ordering::Relaxed),
            faults: self.ctl.faults.load(Ordering::Relaxed),
            jitter_target_ms: j.target_ms(),
            jitter_underruns: j.underruns(),
            jitter_late: j.late(),
        }
    }

    pub fn latency(&self) -> DeviceLatency {
        DeviceLatency {
            input_ns: self.ctl.input_ns.load(Ordering::Relaxed),
            output_ns: self.ctl.output_ns.load(Ordering::Relaxed),
            io_buffer_ns: self.ctl.io_buffer_ns.load(Ordering::Relaxed),
        }
    }

    /// Stereo frames waiting in the render ring.
    pub fn queued_frames(&self) -> usize {
        (self.render.buffer().capacity() - self.render.slots()) / 2
    }

    /// The current route (`CC_ROUTE_*`).
    pub fn route(&self) -> u32 {
        self.ctl.route.load(Ordering::Relaxed)
    }

    /// Host time of the first sample of the last capture and render callbacks.
    pub fn last_callbacks_ns(&self) -> (u64, u64) {
        (
            self.ctl.last_capture_ns.load(Ordering::Relaxed),
            self.ctl.last_render_ns.load(Ordering::Relaxed),
        )
    }

    pub fn playout(&self) -> &Playout {
        &self.playout
    }

    pub fn playout_mut(&mut self) -> &mut Playout {
        &mut self.playout
    }
}

impl AudioPipe {
    /// Splits the pipe for a session's two threads: the uplink side (capture frames) and the
    /// playout side (packets in, render ring out). Each is owned by one thread; no lock between.
    pub fn split(self) -> (UplinkSide, PlayoutSide) {
        (
            UplinkSide {
                ctl: self.ctl.clone(),
                frames: self.frames,
            },
            PlayoutSide {
                ctl: self.ctl,
                render: self.render,
                playout: self.playout,
            },
        )
    }

    /// The pipe again, from the two sides of one [`AudioPipe::split`].
    pub fn from_sides(up: UplinkSide, play: PlayoutSide) -> AudioPipe {
        assert!(Arc::ptr_eq(&up.ctl, &play.ctl), "sides of one pipe");
        AudioPipe {
            ctl: play.ctl,
            frames: up.frames,
            render: play.render,
            playout: play.playout,
        }
    }
}

/// The uplink thread's part of a split [`AudioPipe`].
pub struct UplinkSide {
    ctl: Arc<Ctl>,
    frames: Consumer<CapturedFrame>,
}

impl UplinkSide {
    /// The next 10 ms uplink frame, if one is complete.
    pub fn take_frame(&mut self) -> Option<CapturedFrame> {
        self.frames.pop().ok()
    }

    /// The thread the capture end unparks per 480 samples (None: nobody).
    pub fn register(&mut self, t: Option<Thread>) {
        self.ctl.uplink.set(t);
    }

    /// Counts a fault (the uplink thread caught a panic).
    pub fn note_fault(&self) {
        self.ctl.fault();
    }

    /// Whether `f` may go out: only probe frames in probe mode, only mic frames outside it.
    pub fn sendable(&self, f: &CapturedFrame) -> bool {
        f.probe == self.ctl.probe_on.load(Ordering::Acquire)
    }
}

/// The playout thread's part of a split [`AudioPipe`].
pub struct PlayoutSide {
    ctl: Arc<Ctl>,
    render: Producer<f32>,
    playout: Playout,
}

impl PlayoutSide {
    /// A downlink RTP packet (as [`AudioPipe::push_packet`]).
    pub fn push_packet(&mut self, seq: u16, rtp_ts: u32, payload: &[u8]) {
        self.playout.jitter_mut().push(seq, rtp_ts, payload);
    }

    /// Keeps the render ring filled.
    pub fn fill(&mut self) {
        self.playout.fill(&mut self.render);
    }

    /// The thread the render end unparks after every callback (None: nobody).
    pub fn register(&mut self, t: Option<Thread>) {
        self.ctl.playout.set(t);
    }

    /// Counts a fault (the playout thread caught a panic).
    pub fn note_fault(&self) {
        self.ctl.fault();
    }

    pub fn set_ear(&mut self, ear: Ear) {
        self.ctl.ear.store(ear as u32, Ordering::Relaxed);
        self.playout.set_ear(ear);
    }

    pub fn ring(&mut self, on: bool) {
        self.playout.tones_mut().ring(on);
    }

    pub fn signal(&mut self) {
        self.playout.tones_mut().signal();
    }

    /// As [`AudioPipe::set_sidetone_db`].
    pub fn set_sidetone_db(&mut self, db: Option<f32>) {
        self.ctl
            .sidetone
            .store(sidetone_gain(db).to_bits(), Ordering::Relaxed);
    }

    /// Raises the jitter floor to `min_ms` (capped at the ceiling); never lowers it. The target
    /// moves up with it (no allocation: a clamp). The floor now.
    pub fn raise_jitter_floor(&mut self, min_ms: u32) -> u32 {
        let j = self.playout.jitter_mut();
        let c = j.config();
        if min_ms > c.min_ms {
            j.set_config(JitterConfig {
                min_ms: min_ms.min(c.max_ms),
                ..c
            });
        }
        j.config().min_ms
    }

    pub fn playout(&self) -> &Playout {
        &self.playout
    }
}
