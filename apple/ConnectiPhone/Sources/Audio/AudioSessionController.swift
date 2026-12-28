import AVFoundation
import ConnectAudioC
import ConnectCore
import ConnectKit
import Foundation

/// The OS audio session for the app: `.playAndRecord` with the options of plan decision 13,
/// 48 kHz and a 5 ms IO buffer preferred; the actual latencies go to the core after every
/// activation and route change. It forwards interruptions, route changes and media services
/// resets to the `AudioSessionCoordinator` (ConnectKit), which decides what the core is told
/// (`route_changed`, `audio_interrupted`, `set_mic`) and when the unit is rebuilt.
@MainActor
final class AudioSessionController: AudioSessionDriver {
    weak var coordinator: AudioSessionCoordinator?

    private let session = AVAudioSession.sharedInstance()
    private let port: AudioPort
    private var observers: [NSObjectProtocol] = []

    init(port: AudioPort) {
        self.port = port
        let center = NotificationCenter.default
        observers.append(
            center.addObserver(forName: AVAudioSession.interruptionNotification, object: session, queue: .main) {
                [weak self] n in
                let info = Self.interruption(n)
                MainActor.assumeIsolated { self?.interruption(info) }
            })
        observers.append(
            center.addObserver(forName: AVAudioSession.routeChangeNotification, object: session, queue: .main) {
                [weak self] n in
                let reason = Self.routeReason(n)
                MainActor.assumeIsolated { self?.coordinator?.routeChanged(reason: reason) }
            })
        observers.append(
            center.addObserver(
                forName: AVAudioSession.mediaServicesWereLostNotification, object: session, queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated { self?.coordinator?.mediaServicesLost() }
            })
        observers.append(
            center.addObserver(
                forName: AVAudioSession.mediaServicesWereResetNotification, object: session, queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated { self?.coordinator?.mediaServicesReset() }
            })
    }

    deinit {
        for o in observers {
            NotificationCenter.default.removeObserver(o)
        }
    }

    // MARK: - AudioSessionDriver

    func activate(mode: SessionMode) throws {
        try session.setCategory(.playAndRecord, mode: mode.avMode, options: AudioRoutePolicy.categoryOptions)
        try session.setPreferredSampleRate(48_000)
        try session.setPreferredIOBufferDuration(0.005)
        try session.setActive(true)
    }

    func deactivate() {
        try? session.setActive(false, options: .notifyOthersOnDeactivation)
    }

    func setMode(_ mode: SessionMode) throws {
        try session.setMode(mode.avMode)
    }

    func currentDecision() -> RouteDecision {
        let route = session.currentRoute
        return AudioRoutePolicy.decide(
            outputs: route.outputs.map(\.portType), inputs: route.inputs.map(\.portType))
    }

    var inputAvailable: Bool { session.isInputAvailable }

    func reportLatency() {
        cc_audio_set_latency(
            OpaquePointer(bitPattern: UInt(port.raw())), Self.ns(session.inputLatency),
            Self.ns(session.outputLatency), Self.ns(session.ioBufferDuration))
    }

    // MARK: -

    private enum Interruption {
        case began
        case ended(shouldResume: Bool)
        case unknown
    }

    private func interruption(_ i: Interruption) {
        switch i {
        case .began: coordinator?.interruptionBegan()
        case .ended(let resume): coordinator?.interruptionEnded(shouldResume: resume)
        case .unknown: break
        }
    }

    private nonisolated static func interruption(_ n: Notification) -> Interruption {
        guard let raw = n.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt,
            let type = AVAudioSession.InterruptionType(rawValue: raw)
        else { return .unknown }
        switch type {
        case .began:
            return .began
        case .ended:
            let opts = (n.userInfo?[AVAudioSessionInterruptionOptionKey] as? UInt).map(
                AVAudioSession.InterruptionOptions.init(rawValue:)) ?? []
            return .ended(shouldResume: opts.contains(.shouldResume))
        @unknown default:
            return .unknown
        }
    }

    private nonisolated static func routeReason(_ n: Notification) -> RouteChangeReason {
        guard let raw = n.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt,
            let reason = AVAudioSession.RouteChangeReason(rawValue: raw)
        else { return .unknown }
        switch reason {
        case .newDeviceAvailable: return .newDeviceAvailable
        case .oldDeviceUnavailable: return .oldDeviceUnavailable
        case .categoryChange: return .categoryChange
        case .override: return .override
        case .wakeFromSleep: return .wakeFromSleep
        case .noSuitableRouteForCategory: return .noSuitableRouteForCategory
        case .routeConfigurationChange: return .routeConfigurationChange
        case .unknown: return .unknown
        @unknown default: return .unknown
        }
    }

    private nonisolated static func ns(_ seconds: TimeInterval) -> UInt32 {
        UInt32(clamping: Int((max(0, seconds) * 1e9).rounded()))
    }
}
