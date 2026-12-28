// connect-core's audio ABI (implemented in crates/connect-core/src/audio/ffi.rs) and the AudioUnit
// IO callbacks built on it (io_callbacks.c).
//
// The cc_audio_* functions are wait-free and allocation-free for any frame count from 1 to 4096 and
// never unwind into C: a refused call (null pointer, frame count out of range) or an internal fault
// writes silence where it has an output and counts a fault. Capture and render may run on different
// threads at the same time; each touches only its own end, the setters only atomics.

#ifndef CONNECT_AUDIO_H
#define CONNECT_AUDIO_H

#include <stdint.h>
#include <AudioToolbox/AudioToolbox.h>

#ifdef __cplusplus
extern "C" {
#endif

/// Owned by Rust; valid while the AudioPort (ConnectClient.audioPort()) lives.
typedef struct CcAudio CcAudio;

/// Route codes for cc_audio_set_route.
#define CC_ROUTE_HEADSET 0u   // wired headset, headphones, USB audio, line out: sidetone allowed
#define CC_ROUTE_SPEAKER 1u   // built-in receiver or speaker (voice processing on): no sidetone
#define CC_ROUTE_BLUETOOTH 2u // Bluetooth HFP/LE: no sidetone

/// Largest frame count one call (and one IO callback) may carry.
#define CC_IO_MAX_FRAMES 4096u

/// One input callback's mono samples; `first_sample_host_ns` is the IO cycle's host time in ns.
void cc_audio_capture(CcAudio *a, const float *mono, uint32_t frames, uint64_t first_sample_host_ns);
/// One output callback: `frames` interleaved stereo frames written into `interleaved_lr`.
void cc_audio_render(CcAudio *a, float *interleaved_lr, uint32_t frames, uint64_t first_sample_host_ns);
/// Device-reported latencies (AVAudioSession inputLatency/outputLatency/ioBufferDuration), in ns.
void cc_audio_set_latency(CcAudio *a, uint32_t input_ns, uint32_t output_ns, uint32_t io_buffer_ns);
/// The current route (CC_ROUTE_*).
void cc_audio_set_route(CcAudio *a, uint32_t route);

/// The refCon of both IO callbacks. `scratch` is one mono float buffer preallocated for
/// CC_IO_MAX_FRAMES frames, so the input callback never allocates.
typedef struct CcIoContext {
    AudioUnit unit;
    CcAudio *audio;
    AudioBufferList *scratch;
} CcIoContext;

/// A context for `unit` and `audio` (CcAudio pointer from AudioPort.raw()). Call off the IO thread,
/// before the unit starts; NULL when out of memory. The context holds a raw `CcAudio *` and does not
/// keep the AudioPort alive: the caller holds the AudioPort (or its ConnectClient) for as long as the
/// unit can call back.
///
/// Teardown order (never another):
///   1. AudioOutputUnitStop, then AudioUnitUninitialize (no IO callback runs after these return)
///   2. cc_io_context_destroy
///   3. release the AudioPort / ConnectClient
/// Releasing the AudioPort first frees the CcAudio while the IO thread may still render into it.
CcIoContext *cc_io_context_create(AudioUnit unit, CcAudio *audio);
/// Frees a context from cc_io_context_create, after the unit has stopped and been uninitialized
/// (teardown step 2 above). NULL is ignored.
void cc_io_context_destroy(CcIoContext *ctx);

/// Installs both IO callbacks on ctx->unit with ctx as their refCon: cc_input_proc as
/// kAudioOutputUnitProperty_SetInputCallback (input bus 1) and cc_render_proc as
/// kAudioUnitProperty_SetRenderCallback (output bus 0, input scope). Call before
/// AudioUnitInitialize. noErr, or the status of the first AudioUnitSetProperty that failed.
OSStatus cc_io_install_callbacks(CcIoContext *ctx);

/// As cc_io_install_callbacks, with cc_render_mono_proc on the output bus (a unit that refuses the
/// interleaved stereo output format: Voice-Processing IO on some devices).
OSStatus cc_io_install_callbacks_mono(CcIoContext *ctx);

/// How many times cc_render_proc has run on this context (diagnostics and the app's smoke tests).
/// Any thread; NULL reads 0.
uint64_t cc_io_context_render_count(const CcIoContext *ctx);

/// The largest absolute input sample captured since the previous call (0 to 1 for a full-scale
/// mic), then reset to 0: the panel's mic meter. Any thread; NULL reads 0.
float cc_io_context_take_input_peak(CcIoContext *ctx);

/// kAudioOutputUnitProperty_SetInputCallback: pulls the input bus into the scratch buffer with
/// AudioUnitRender (mono float), then cc_audio_capture.
OSStatus cc_input_proc(void *inRefCon, AudioUnitRenderActionFlags *ioActionFlags,
                       const AudioTimeStamp *inTimeStamp, UInt32 inBusNumber,
                       UInt32 inNumberFrames, AudioBufferList *ioData);

/// kAudioUnitProperty_SetRenderCallback on the output bus (interleaved stereo float): cc_audio_render
/// straight into ioData. Any other buffer layout renders silence and counts a fault.
OSStatus cc_render_proc(void *inRefCon, AudioUnitRenderActionFlags *ioActionFlags,
                        const AudioTimeStamp *inTimeStamp, UInt32 inBusNumber,
                        UInt32 inNumberFrames, AudioBufferList *ioData);

/// kAudioUnitProperty_SetRenderCallback for a mono float output bus: the core's stereo render into
/// the context's preallocated buffer, folded to (L + R) / 2. Any other layout renders silence and
/// counts a fault.
OSStatus cc_render_mono_proc(void *inRefCon, AudioUnitRenderActionFlags *ioActionFlags,
                             const AudioTimeStamp *inTimeStamp, UInt32 inBusNumber,
                             UInt32 inNumberFrames, AudioBufferList *ioData);

#ifdef __cplusplus
}
#endif

#endif // CONNECT_AUDIO_H
