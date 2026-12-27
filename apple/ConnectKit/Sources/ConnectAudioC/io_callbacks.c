// AudioUnit IO callbacks on connect-core's audio ABI. Real-time rules: never allocate, lock, log or
// call Swift here; everything they touch was allocated by cc_io_context_create.

#include "connect_audio.h"

#include <mach/mach_time.h>
#include <pthread.h>
#include <stdlib.h>
#include <string.h>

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
    CcIoContext *ctx = calloc(1, sizeof *ctx);
    AudioBufferList *abl = calloc(1, sizeof(AudioBufferList) + CC_IO_MAX_FRAMES * sizeof(float));
    if (ctx == NULL || abl == NULL) {
        free(ctx);
        free(abl);
        return NULL;
    }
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
    free(ctx);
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
    cc_audio_capture(ctx->audio, (const float *)b->mData, inNumberFrames, cc_host_ns(inTimeStamp));
    return noErr;
}

OSStatus cc_render_proc(void *inRefCon, AudioUnitRenderActionFlags *ioActionFlags,
                        const AudioTimeStamp *inTimeStamp, UInt32 inBusNumber,
                        UInt32 inNumberFrames, AudioBufferList *ioData) {
    (void)inBusNumber;
    CcIoContext *ctx = (CcIoContext *)inRefCon;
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
