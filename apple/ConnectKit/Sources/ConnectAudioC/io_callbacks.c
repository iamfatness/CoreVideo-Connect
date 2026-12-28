// AudioUnit IO callbacks on connect-core's audio ABI. Real-time rules: never allocate, lock, log or
// call Swift here; everything they touch was allocated by cc_io_context_create.

#include "connect_audio.h"

#include <mach/mach_time.h>
#include <math.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>

// The context behind a CcIoContext pointer: the public fields first (a CcIoContext * is the
// address of a CcIoContextImpl), then the counters the IO callbacks keep with relaxed atomics.
typedef struct CcIoContextImpl {
    CcIoContext pub;
    _Atomic uint64_t renders;
    // Bits of a float: the input peak since the last cc_io_context_take_input_peak.
    _Atomic uint32_t peak_bits;
    // Interleaved stereo for CC_IO_MAX_FRAMES frames: the core's render before the mono fold.
    float *stereo;
} CcIoContextImpl;

static inline CcIoContextImpl *cc_impl(const CcIoContext *ctx) {
    return (CcIoContextImpl *)ctx;
}

static mach_timebase_info_data_t cc_timebase;
static pthread_once_t cc_timebase_once = PTHREAD_ONCE_INIT;

static void cc_timebase_init(void) {
    mach_timebase_info(&cc_timebase);
}

// The IO cycle's host time in ns (mach ticks scaled by the timebase); 0 when the time stamp has no
// valid host time.
static inline uint64_t cc_host_ns(const AudioTimeStamp *ts) {
    if (ts == NULL || (ts->mFlags & kAudioTimeStampHostTimeValid) == 0) {
        return 0;
    }
    uint64_t t = ts->mHostTime;
    uint64_t n = cc_timebase.numer, d = cc_timebase.denom;
    return (t / d) * n + (t % d) * n / d;
}

// The scratch list and its samples are one block: the data pointer is restored before every
// render, since a unit may point mData at its own buffer.
static inline float *cc_scratch_samples(AudioBufferList *abl) {
    return (float *)(abl + 1);
}

CcIoContext *cc_io_context_create(AudioUnit unit, CcAudio *audio) {
    pthread_once(&cc_timebase_once, cc_timebase_init);
    CcIoContextImpl *impl = calloc(1, sizeof *impl);
    AudioBufferList *abl = calloc(1, sizeof(AudioBufferList) + CC_IO_MAX_FRAMES * sizeof(float));
    float *stereo = calloc(2 * CC_IO_MAX_FRAMES, sizeof(float));
    if (impl == NULL || abl == NULL || stereo == NULL) {
        free(impl);
        free(abl);
        free(stereo);
        return NULL;
    }
    impl->stereo = stereo;
    atomic_init(&impl->renders, 0);
    atomic_init(&impl->peak_bits, 0);
    CcIoContext *ctx = &impl->pub;
    abl->mNumberBuffers = 1;
    abl->mBuffers[0].mNumberChannels = 1;
    abl->mBuffers[0].mDataByteSize = CC_IO_MAX_FRAMES * sizeof(float);
    abl->mBuffers[0].mData = cc_scratch_samples(abl);
    ctx->unit = unit;
    ctx->audio = audio;
    ctx->scratch = abl;
    return ctx;
}

void cc_io_context_destroy(CcIoContext *ctx) {
    if (ctx == NULL) {
        return;
    }
    free(ctx->scratch);
    free(cc_impl(ctx)->stereo);
    free(cc_impl(ctx));
}

OSStatus cc_io_install_callbacks(CcIoContext *ctx) {
    if (ctx == NULL || ctx->unit == NULL) {
        return kAudio_ParamError;
    }
    AURenderCallbackStruct in = {cc_input_proc, ctx};
    OSStatus st = AudioUnitSetProperty(ctx->unit, kAudioOutputUnitProperty_SetInputCallback,
                                       kAudioUnitScope_Global, 1, &in, sizeof in);
    if (st != noErr) {
        return st;
    }
    AURenderCallbackStruct out = {cc_render_proc, ctx};
    return AudioUnitSetProperty(ctx->unit, kAudioUnitProperty_SetRenderCallback,
                                kAudioUnitScope_Input, 0, &out, sizeof out);
}

OSStatus cc_io_install_callbacks_mono(CcIoContext *ctx) {
    if (ctx == NULL || ctx->unit == NULL) {
        return kAudio_ParamError;
    }
    AURenderCallbackStruct in = {cc_input_proc, ctx};
    OSStatus st = AudioUnitSetProperty(ctx->unit, kAudioOutputUnitProperty_SetInputCallback,
                                       kAudioUnitScope_Global, 1, &in, sizeof in);
    if (st != noErr) {
        return st;
    }
    AURenderCallbackStruct out = {cc_render_mono_proc, ctx};
    return AudioUnitSetProperty(ctx->unit, kAudioUnitProperty_SetRenderCallback,
                                kAudioUnitScope_Input, 0, &out, sizeof out);
}

uint64_t cc_io_context_render_count(const CcIoContext *ctx) {
    if (ctx == NULL) {
        return 0;
    }
    return atomic_load_explicit(&cc_impl(ctx)->renders, memory_order_relaxed);
}

float cc_io_context_take_input_peak(CcIoContext *ctx) {
    if (ctx == NULL) {
        return 0.0f;
    }
    uint32_t bits = atomic_exchange_explicit(&cc_impl(ctx)->peak_bits, 0, memory_order_relaxed);
    float peak;
    memcpy(&peak, &bits, sizeof peak);
    return peak;
}

// The input callback's meter: raises the stored peak (one writer, the IO thread; a reader's
// reset racing it at worst keeps one old peak for one more read).
static inline void cc_note_peak(CcIoContext *ctx, const float *mono, UInt32 frames) {
    float peak = 0.0f;
    for (UInt32 i = 0; i < frames; i++) {
        float a = fabsf(mono[i]);
        if (a > peak) {
            peak = a;
        }
    }
    _Atomic uint32_t *slot = &cc_impl(ctx)->peak_bits;
    uint32_t old_bits = atomic_load_explicit(slot, memory_order_relaxed);
    float old;
    memcpy(&old, &old_bits, sizeof old);
    if (peak > old) {
        uint32_t bits;
        memcpy(&bits, &peak, sizeof bits);
        atomic_store_explicit(slot, bits, memory_order_relaxed);
    }
}

OSStatus cc_input_proc(void *inRefCon, AudioUnitRenderActionFlags *ioActionFlags,
                       const AudioTimeStamp *inTimeStamp, UInt32 inBusNumber,
                       UInt32 inNumberFrames, AudioBufferList *ioData) {
    (void)ioData;
    CcIoContext *ctx = (CcIoContext *)inRefCon;
    if (ctx == NULL) {
        return kAudio_ParamError;
    }
    if (inNumberFrames == 0 || inNumberFrames > CC_IO_MAX_FRAMES) {
        // A NULL buffer is refused by the core and counted as a fault.
        cc_audio_capture(ctx->audio, NULL, inNumberFrames, 0);
        return noErr;
    }
    AudioBuffer *b = &ctx->scratch->mBuffers[0];
    b->mNumberChannels = 1;
    b->mDataByteSize = inNumberFrames * (UInt32)sizeof(float);
    b->mData = cc_scratch_samples(ctx->scratch);
    OSStatus st = AudioUnitRender(ctx->unit, ioActionFlags, inTimeStamp, inBusNumber,
                                  inNumberFrames, ctx->scratch);
    if (st != noErr) {
        cc_audio_capture(ctx->audio, NULL, inNumberFrames, 0);
        return st;
    }
    cc_note_peak(ctx, (const float *)b->mData, inNumberFrames);
    cc_audio_capture(ctx->audio, (const float *)b->mData, inNumberFrames, cc_host_ns(inTimeStamp));
    return noErr;
}

OSStatus cc_render_proc(void *inRefCon, AudioUnitRenderActionFlags *ioActionFlags,
                        const AudioTimeStamp *inTimeStamp, UInt32 inBusNumber,
                        UInt32 inNumberFrames, AudioBufferList *ioData) {
    (void)inBusNumber;
    CcIoContext *ctx = (CcIoContext *)inRefCon;
    if (ctx != NULL) {
        atomic_fetch_add_explicit(&cc_impl(ctx)->renders, 1, memory_order_relaxed);
    }
    if (ioData == NULL) {
        return kAudio_ParamError;
    }
    AudioBuffer *b = &ioData->mBuffers[0];
    if (ctx != NULL && ioData->mNumberBuffers == 1 && b->mNumberChannels == 2 && b->mData != NULL &&
        (uint64_t)b->mDataByteSize >= (uint64_t)inNumberFrames * 2 * sizeof(float)) {
        cc_audio_render(ctx->audio, (float *)b->mData, inNumberFrames, cc_host_ns(inTimeStamp));
        return noErr;
    }
    // Not the interleaved stereo float layout the unit is configured with: silence, counted.
    for (UInt32 i = 0; i < ioData->mNumberBuffers; i++) {
        if (ioData->mBuffers[i].mData != NULL) {
            memset(ioData->mBuffers[i].mData, 0, ioData->mBuffers[i].mDataByteSize);
        }
    }
    if (ctx != NULL) {
        cc_audio_render(ctx->audio, NULL, inNumberFrames, 0);
    }
    if (ioActionFlags != NULL) {
        *ioActionFlags |= kAudioUnitRenderAction_OutputIsSilence;
    }
    return noErr;
}

OSStatus cc_render_mono_proc(void *inRefCon, AudioUnitRenderActionFlags *ioActionFlags,
                             const AudioTimeStamp *inTimeStamp, UInt32 inBusNumber,
                             UInt32 inNumberFrames, AudioBufferList *ioData) {
    (void)inBusNumber;
    CcIoContext *ctx = (CcIoContext *)inRefCon;
    if (ctx != NULL) {
        atomic_fetch_add_explicit(&cc_impl(ctx)->renders, 1, memory_order_relaxed);
    }
    if (ioData == NULL) {
        return kAudio_ParamError;
    }
    AudioBuffer *b = &ioData->mBuffers[0];
    if (ctx != NULL && ioData->mNumberBuffers == 1 && b->mNumberChannels == 1 && b->mData != NULL &&
        inNumberFrames <= CC_IO_MAX_FRAMES &&
        (uint64_t)b->mDataByteSize >= (uint64_t)inNumberFrames * sizeof(float)) {
        float *lr = cc_impl(ctx)->stereo;
        float *out = (float *)b->mData;
        cc_audio_render(ctx->audio, lr, inNumberFrames, cc_host_ns(inTimeStamp));
        for (UInt32 i = 0; i < inNumberFrames; i++) {
            out[i] = 0.5f * (lr[2 * i] + lr[2 * i + 1]);
        }
        return noErr;
    }
    for (UInt32 i = 0; i < ioData->mNumberBuffers; i++) {
        if (ioData->mBuffers[i].mData != NULL) {
            memset(ioData->mBuffers[i].mData, 0, ioData->mBuffers[i].mDataByteSize);
        }
    }
    if (ctx != NULL) {
        cc_audio_render(ctx->audio, NULL, inNumberFrames, 0);
    }
    if (ioActionFlags != NULL) {
        *ioActionFlags |= kAudioUnitRenderAction_OutputIsSilence;
    }
    return noErr;
}
