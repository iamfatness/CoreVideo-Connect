import ConnectCore
#if os(iOS)
import AVFoundation
#endif

/// An audio session port, as the route policy sees it. `AVAudioSession.Port` maps onto it on iOS
/// (`AudioPortKind(_:)`); the policy itself is platform neutral so it is tested on the macOS host
/// too (AVAudioSession does not exist on macOS).
public enum AudioPortKind: Sendable, CaseIterable {
    case builtInReceiver
    case builtInSpeaker
    case builtInMic
    case headphones
    case headsetMic
    case usbAudio
    case lineOut
    case bluetoothHFP
    case bluetoothLE
    case bluetoothA2DP
    /// AirPlay, HDMI, car audio, line in, anything else.
    case other
}

/// The audio session mode a route runs in (`AVAudioSession.Mode` on iOS: `avMode`).
public enum SessionMode: Sendable, Equatable {
    /// `.voiceChat`: the built-in speaker or receiver, with Voice-Processing IO.
    case voiceChat
    /// `.default`: headset and Bluetooth routes, plain Remote IO.
    case standard
}

/// What the audio device does on a route (plan decision 4): Voice-Processing IO only where there
/// is an acoustic echo path (built-in receiver or speaker, or an output whose path is unknown).
public struct RouteDecision: Sendable, Equatable {
    public let route: Route
    public let voiceProcessing: Bool
    public let mode: SessionMode

    public init(route: Route, voiceProcessing: Bool, mode: SessionMode) {
        self.route = route
        self.voiceProcessing = voiceProcessing
        self.mode = mode
    }

    public static let speaker = RouteDecision(route: .speaker, voiceProcessing: true, mode: .voiceChat)
    public static let headset = RouteDecision(route: .headset, voiceProcessing: false, mode: .standard)
    public static let bluetooth = RouteDecision(route: .bluetooth, voiceProcessing: false, mode: .standard)
}

/// The route policy (plan Task 9): built-in receiver or speaker -> `.speaker` with VPIO and
/// `.voiceChat`; headphones, headset mic, USB audio, line out -> `.headset`, no VPIO, `.default`;
/// Bluetooth HFP or LE -> `.bluetooth`, no VPIO, `.default`.
///
/// Only wired ports give `.headset`: the core keeps its low jitter floor (10 ms on wired Ethernet)
/// on `.headset` only and raises the live floor to 20 ms when the route leaves it (Task 6).
public enum AudioRoutePolicy {
    /// The session's category options (plan decision 13): Bluetooth HFP and the speaker (not the
    /// receiver) when nothing else is plugged in. 0x4 is `.allowBluetoothHFP`, named `.allowBluetooth`
    /// before the iOS 26 SDK (same bit).
    #if os(iOS)
    public static var categoryOptions: AVAudioSession.CategoryOptions {
        #if compiler(>=6.2)
        return [.allowBluetoothHFP, .defaultToSpeaker]
        #else
        return [.allowBluetooth, .defaultToSpeaker]
        #endif
    }
    #endif

    /// The decision for a route: its outputs first (the echo path is the output), then its inputs
    /// when it has no output.
    public static func decide(outputs: [AudioPortKind], inputs: [AudioPortKind]) -> RouteDecision {
        if let d = byOutput(outputs) {
            return d
        }
        if inputs.contains(where: { $0 == .bluetoothHFP || $0 == .bluetoothLE }) {
            return .bluetooth
        }
        if inputs.contains(where: { $0 == .headsetMic || $0 == .usbAudio }) {
            return .headset
        }
        return .speaker
    }

    private static func byOutput(_ outputs: [AudioPortKind]) -> RouteDecision? {
        guard !outputs.isEmpty else { return nil }
        // Any output with an acoustic path wins: echo cancellation must run.
        if outputs.contains(where: { $0 == .builtInReceiver || $0 == .builtInSpeaker || $0 == .other }) {
            return .speaker
        }
        if outputs.contains(where: { $0 == .bluetoothHFP || $0 == .bluetoothLE || $0 == .bluetoothA2DP }) {
            return .bluetooth
        }
        if outputs.contains(where: { $0 == .headphones || $0 == .usbAudio || $0 == .lineOut || $0 == .headsetMic }) {
            return .headset
        }
        return .speaker
    }
}

#if os(iOS)
extension AudioPortKind {
    public init(_ port: AVAudioSession.Port) {
        switch port {
        case .builtInReceiver: self = .builtInReceiver
        case .builtInSpeaker: self = .builtInSpeaker
        case .builtInMic: self = .builtInMic
        case .headphones: self = .headphones
        case .headsetMic: self = .headsetMic
        case .usbAudio: self = .usbAudio
        case .lineOut: self = .lineOut
        case .bluetoothHFP: self = .bluetoothHFP
        case .bluetoothLE: self = .bluetoothLE
        case .bluetoothA2DP: self = .bluetoothA2DP
        default: self = .other
        }
    }
}

extension AudioRoutePolicy {
    public static func decide(outputs: [AVAudioSession.Port], inputs: [AVAudioSession.Port]) -> RouteDecision {
        decide(outputs: outputs.map(AudioPortKind.init), inputs: inputs.map(AudioPortKind.init))
    }
}

extension SessionMode {
    public var avMode: AVAudioSession.Mode {
        switch self {
        case .voiceChat: return .voiceChat
        case .standard: return .default
        }
    }
}
#endif
