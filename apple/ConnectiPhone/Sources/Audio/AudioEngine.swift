import AudioToolbox
import ConnectAudioC
import ConnectCore
import ConnectKit
import Foundation

/// The app's audio device (plan decision 4): one IO unit, Voice-Processing IO on the built-in
/// receiver or speaker, plain Remote IO on every other route; 48 kHz float, interleaved stereo out,
/// mono in. The C callbacks (`cc_input_proc`, `cc_render_proc`) do all the IO work on the
/// connect-core audio ABI; nothing here runs on the IO thread.
///
/// One `AudioPort` for the engine's whole life: `rebuild` makes a new unit on the same port.
/// Teardown follows connect_audio.h: unit stop and uninitialize, then `cc_io_context_destroy`,
/// then (with the engine) the port.
final class AudioEngine {
    enum Failure: Error, CustomStringConvertible {
        case noComponent
        case noContext
        case status(String, OSStatus)

        var description: String {
            switch self {
            case .noComponent: return "no IO audio component"
            case .noContext: return "cc_io_context_create failed"
            case .status(let step, let st): return "\(step): OSStatus \(st)"
            }
        }
    }

    let port: AudioPort
    private var unit: AudioUnit?
    private var context: UnsafeMutablePointer<CcIoContext>?
    private(set) var voiceProcessing = false

    init(port: AudioPort) {
        self.port = port
    }

    deinit {
        teardown()
    }

    var isRunning: Bool { unit != nil }

    /// Render callbacks run by the current unit (0 when stopped).
    var renderCount: UInt64 {
        guard let c = context else { return 0 }
        return cc_io_context_render_count(c)
    }

    /// The input peak (0...1) since the previous read: the mic meter.
    func takeInputPeak() -> Float {
        guard let c = context else { return 0 }
        return cc_io_context_take_input_peak(c)
    }

    func start(for decision: RouteDecision) throws {
        teardown()
        try build(voiceProcessing: decision.voiceProcessing)
    }

    /// Tears the unit down and builds a new one for `decision`, on the same port.
    func rebuild(for decision: RouteDecision) throws {
        try start(for: decision)
    }

    func stop() {
        teardown()
    }

    // MARK: -

    private func build(voiceProcessing vp: Bool) throws {
        var desc = AudioComponentDescription(
            componentType: kAudioUnitType_Output,
            componentSubType: vp ? kAudioUnitSubType_VoiceProcessingIO : kAudioUnitSubType_RemoteIO,
            componentManufacturer: kAudioUnitManufacturer_Apple,
            componentFlags: 0,
            componentFlagsMask: 0)
        guard let component = AudioComponentFindNext(nil, &desc) else { throw Failure.noComponent }
        var made: AudioUnit?
        try check("AudioComponentInstanceNew", AudioComponentInstanceNew(component, &made))
        guard let u = made else { throw Failure.noComponent }
        unit = u
        voiceProcessing = vp
        do {
            var on: UInt32 = 1
            let u32 = UInt32(MemoryLayout<UInt32>.size)
            try check(
                "enable input",
                AudioUnitSetProperty(u, kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Input, 1, &on, u32))
            try check(
                "enable output",
                AudioUnitSetProperty(u, kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Output, 0, &on, u32))

            let asbdSize = UInt32(MemoryLayout<AudioStreamBasicDescription>.size)
            var out = Self.floatFormat(channels: 2)
            try check(
                "output format",
                AudioUnitSetProperty(u, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, 0, &out, asbdSize))
            var mic = Self.floatFormat(channels: 1)
            try check(
                "input format",
                AudioUnitSetProperty(u, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Output, 1, &mic, asbdSize))
            // With the screen off iOS may run 4096-frame slices; the callbacks take up to that.
            var maxFrames = UInt32(CC_IO_MAX_FRAMES)
            try check(
                "max frames",
                AudioUnitSetProperty(
                    u, kAudioUnitProperty_MaximumFramesPerSlice, kAudioUnitScope_Global, 0, &maxFrames, u32))

            guard let c = cc_io_context_create(u, OpaquePointer(bitPattern: UInt(port.raw()))) else {
                throw Failure.noContext
            }
            context = c
            try check("callbacks", cc_io_install_callbacks(c))
            try check("AudioUnitInitialize", AudioUnitInitialize(u))
            try check("AudioOutputUnitStart", AudioOutputUnitStart(u))
        } catch {
            teardown()
            throw error
        }
    }

    /// connect_audio.h teardown: stop and uninitialize (no callback runs after), destroy the
    /// context, dispose of the unit. The port stays.
    private func teardown() {
        guard let u = unit else { return }
        AudioOutputUnitStop(u)
        AudioUnitUninitialize(u)
        if let c = context {
            cc_io_context_destroy(c)
            context = nil
        }
        AudioComponentInstanceDispose(u)
        unit = nil
    }

    private func check(_ step: String, _ st: OSStatus) throws {
        if st != noErr {
            throw Failure.status(step, st)
        }
    }

    private static func floatFormat(channels: UInt32) -> AudioStreamBasicDescription {
        AudioStreamBasicDescription(
            mSampleRate: 48_000,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
            mBytesPerPacket: 4 * channels,
            mFramesPerPacket: 1,
            mBytesPerFrame: 4 * channels,
            mChannelsPerFrame: channels,
            mBitsPerChannel: 32,
            mReserved: 0)
    }
}

// Declared in an extension so the class is not inferred main-actor isolated from the protocol:
// `deinit` tears the unit down.
extension AudioEngine: AudioEngineControl {}
