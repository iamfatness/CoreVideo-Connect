import AudioToolbox
import ConnectAudioC
import ConnectCore
import ConnectKit
import Foundation
import os

/// The app's audio device (plan decision 4): one IO unit, Voice-Processing IO on the built-in
/// receiver or speaker, plain Remote IO on every other route; 48 kHz float, interleaved stereo out,
/// mono in. The C callbacks (`cc_input_proc`, `cc_render_proc`, `cc_render_mono_proc`) do all the
/// IO work on the connect-core audio ABI; nothing here runs on the IO thread.
///
/// A speaker route never ends without audio because Voice-Processing IO refuses a format: the
/// engine tries VPIO with stereo output, then VPIO with mono output (the core's stereo folded to
/// mono in C), then Remote IO with stereo output (no echo cancellation), and logs the mode it got.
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

    /// What the unit runs.
    enum Mode: Equatable, CustomStringConvertible {
        case voiceProcessingStereo
        /// VPIO refused the stereo output format: mono output, `(L + R) / 2`.
        case voiceProcessingMono
        /// Plain Remote IO, stereo output (headset routes; on a speaker route, the last fallback).
        case remoteIO

        var voiceProcessing: Bool { self != .remoteIO }
        var outputChannels: UInt32 { self == .voiceProcessingMono ? 1 : 2 }

        var description: String {
            switch self {
            case .voiceProcessingStereo: return "VPIO stereo"
            case .voiceProcessingMono: return "VPIO mono"
            case .remoteIO: return "Remote IO"
            }
        }
    }

    /// The AudioUnit calls that can refuse a configuration, injectable for tests.
    struct UnitCalls {
        var setStreamFormat:
            (_ unit: AudioUnit, _ voiceProcessing: Bool, _ scope: AudioUnitScope, _ element: AudioUnitElement,
                _ format: UnsafePointer<AudioStreamBasicDescription>) -> OSStatus
        var initialize: (_ unit: AudioUnit, _ voiceProcessing: Bool) -> OSStatus

        static let system = UnitCalls(
            setStreamFormat: { unit, _, scope, element, format in
                AudioUnitSetProperty(
                    unit, kAudioUnitProperty_StreamFormat, scope, element, format,
                    UInt32(MemoryLayout<AudioStreamBasicDescription>.size))
            },
            initialize: { unit, _ in AudioUnitInitialize(unit) })
    }

    let port: AudioPort
    private let calls: UnitCalls
    private var unit: AudioUnit?
    private var context: UnsafeMutablePointer<CcIoContext>?
    private(set) var mode: Mode?
    private static let log = Logger(subsystem: "io.corevideo.connect", category: "audio")

    init(port: AudioPort, calls: UnitCalls = .system) {
        self.port = port
        self.calls = calls
    }

    deinit {
        teardown()
    }

    var isRunning: Bool { unit != nil }
    var voiceProcessing: Bool { mode?.voiceProcessing ?? false }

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
        let modes: [Mode] =
            decision.voiceProcessing ? [.voiceProcessingStereo, .voiceProcessingMono, .remoteIO] : [.remoteIO]
        var last: Error = Failure.noComponent
        for m in modes {
            do {
                try build(m)
                mode = m
                if m != modes[0] {
                    Self.log.notice("audio unit: \(m.description, privacy: .public) (fallback)")
                }
                return
            } catch {
                Self.log.error("audio unit: \(m.description, privacy: .public) refused: \(String(describing: error), privacy: .public)")
                last = error
            }
        }
        throw last
    }

    /// Tears the unit down and builds a new one for `decision`, on the same port.
    func rebuild(for decision: RouteDecision) throws {
        try start(for: decision)
    }

    func stop() {
        teardown()
    }

    // MARK: -

    private func build(_ m: Mode) throws {
        let vp = m.voiceProcessing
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
        do {
            var on: UInt32 = 1
            let u32 = UInt32(MemoryLayout<UInt32>.size)
            try check(
                "enable input",
                AudioUnitSetProperty(u, kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Input, 1, &on, u32))
            try check(
                "enable output",
                AudioUnitSetProperty(u, kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Output, 0, &on, u32))

            var out = Self.floatFormat(channels: m.outputChannels)
            try check("output format", calls.setStreamFormat(u, vp, kAudioUnitScope_Input, 0, &out))
            var mic = Self.floatFormat(channels: 1)
            try check("input format", calls.setStreamFormat(u, vp, kAudioUnitScope_Output, 1, &mic))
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
            try check(
                "callbacks", m.outputChannels == 1 ? cc_io_install_callbacks_mono(c) : cc_io_install_callbacks(c))
            try check("AudioUnitInitialize", calls.initialize(u, vp))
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
        mode = nil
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
