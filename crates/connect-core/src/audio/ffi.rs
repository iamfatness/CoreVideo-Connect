//! The C audio ABI (plan "Shared interfaces"; header `connect_audio.h` in Task 7), called from
//! the platform's C IO callbacks. Wait-free and allocation-free for any frame count from 1 to
//! 4096, and never unwinds across the boundary: a refused call (null pointer, frame count out of
//! range) or an internal fault writes silence where it has an output and counts a fault.
//!
//! ```c
//! typedef struct CcAudio CcAudio;  // owned by Rust; valid while the AudioPort lives
//! void cc_audio_capture(CcAudio *a, const float *mono, uint32_t frames, uint64_t first_sample_host_ns);
//! void cc_audio_render(CcAudio *a, float *interleaved_lr, uint32_t frames, uint64_t first_sample_host_ns);
//! void cc_audio_set_latency(CcAudio *a, uint32_t input_ns, uint32_t output_ns, uint32_t io_buffer_ns);
//! void cc_audio_set_route(CcAudio *a, uint32_t route);  // CC_ROUTE_HEADSET=0, CC_ROUTE_SPEAKER=1, CC_ROUTE_BLUETOOTH=2
//! ```
//!
//! Capture and render may run on different threads at the same time (macOS with separate input
//! and output devices): each touches only its own end; the setters touch only atomics.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use super::{CaptureEnd, Ctl, RenderEnd};

/// Wired headset, headphones, USB audio, line out: sidetone allowed.
pub const CC_ROUTE_HEADSET: u32 = 0;
/// Built-in receiver or speaker (voice processing on): never sidetone.
pub const CC_ROUTE_SPEAKER: u32 = 1;
/// Bluetooth HFP/LE: never sidetone (its own latency would make it an echo).
pub const CC_ROUTE_BLUETOOTH: u32 = 2;

/// Largest frame count one call may carry.
pub const CC_MAX_FRAMES: u32 = 4096;

/// The two device ends behind the C pointer.
pub struct CcAudio {
    capture: CaptureEnd,
    render: RenderEnd,
    ctl: Arc<Ctl>,
}

impl CcAudio {
    pub fn new(capture: CaptureEnd, render: RenderEnd) -> Box<CcAudio> {
        let ctl = capture.ctl.clone();
        Box::new(CcAudio {
            capture,
            render,
            ctl,
        })
    }

    pub fn into_ends(self) -> (CaptureEnd, RenderEnd) {
        (self.capture, self.render)
    }
}

/// One input callback's mono samples.
///
/// # Safety
///
/// `a` is null or a live `CcAudio` that no other thread is capturing into at the same time;
/// `mono` is null or valid for reading `frames` floats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cc_audio_capture(
    a: *mut CcAudio,
    mono: *const f32,
    frames: u32,
    first_sample_host_ns: u64,
) {
    if a.is_null() {
        return;
    }
    // SAFETY: `a` is live (caller contract); a shared borrow of the atomics-only field.
    let ctl = unsafe { &(*a).ctl };
    if mono.is_null() || frames == 0 || frames > CC_MAX_FRAMES {
        ctl.fault();
        return;
    }
    // SAFETY: this thread is the only capturer (caller contract); the render end, which another
    // thread may be using, is a different field.
    let capture = unsafe { &mut (*a).capture };
    // SAFETY: `mono` is valid for `frames` floats (caller contract).
    let mono = unsafe { std::slice::from_raw_parts(mono, frames as usize) };
    if catch_unwind(AssertUnwindSafe(|| {
        capture.push(mono, first_sample_host_ns)
    }))
    .is_err()
    {
        ctl.fault();
    }
}

/// One output callback: `frames` interleaved stereo frames.
///
/// # Safety
///
/// `a` is null or a live `CcAudio` that no other thread is rendering from at the same time;
/// `interleaved_lr` is null or valid for writing `2 * frames` floats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cc_audio_render(
    a: *mut CcAudio,
    interleaved_lr: *mut f32,
    frames: u32,
    first_sample_host_ns: u64,
) {
    if interleaved_lr.is_null() || frames == 0 {
        if !a.is_null() {
            // SAFETY: `a` is live (caller contract).
            unsafe { (*a).ctl.fault() };
        }
        return;
    }
    // SAFETY: valid for `2 * frames` floats (caller contract).
    let out = unsafe { std::slice::from_raw_parts_mut(interleaved_lr, 2 * frames as usize) };
    if a.is_null() {
        out.fill(0.0);
        return;
    }
    // SAFETY: `a` is live (caller contract).
    let ctl = unsafe { &(*a).ctl };
    if frames > CC_MAX_FRAMES {
        out.fill(0.0);
        ctl.fault();
        return;
    }
    // SAFETY: this thread is the only renderer (caller contract); the capture end is a different
    // field.
    let render = unsafe { &mut (*a).render };
    if catch_unwind(AssertUnwindSafe(|| render.pull(out, first_sample_host_ns))).is_err() {
        out.fill(0.0);
        ctl.fault();
    }
}

/// The device's reported latencies, after each activation and route change.
///
/// # Safety
///
/// `a` is null or a live `CcAudio`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cc_audio_set_latency(
    a: *mut CcAudio,
    input_ns: u32,
    output_ns: u32,
    io_buffer_ns: u32,
) {
    if a.is_null() {
        return;
    }
    // SAFETY: `a` is live (caller contract); atomics only.
    unsafe { (*a).ctl.set_latency(input_ns, output_ns, io_buffer_ns) };
}

/// The current route (`CC_ROUTE_*`; anything else counts as the speaker).
///
/// # Safety
///
/// `a` is null or a live `CcAudio`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cc_audio_set_route(a: *mut CcAudio, route: u32) {
    if a.is_null() {
        return;
    }
    // SAFETY: `a` is live (caller contract); atomics only.
    unsafe { (*a).ctl.set_route(route) };
}
