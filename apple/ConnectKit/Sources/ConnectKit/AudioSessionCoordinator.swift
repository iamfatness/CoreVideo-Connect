import Combine
import ConnectCore
import Foundation

/// Microphone permission (`AVAudioApplication.recordPermission` on iOS).
public enum MicPermission: Sendable, Equatable {
    case undetermined
    case denied
    case granted
}

/// Why the audio route changed (`AVAudioSession.RouteChangeReason`).
public enum RouteChangeReason: Sendable, Equatable {
    case newDeviceAvailable
    case oldDeviceUnavailable
    case categoryChange
    case override
    case wakeFromSleep
    case noSuitableRouteForCategory
    case routeConfigurationChange
    case unknown
}

/// The audio unit, seen from the session logic. The app's `AudioEngine` keeps one `AudioPort` for
/// its whole life; `rebuild` tears the unit down and makes a new one on the same port.
@MainActor
public protocol AudioEngineControl: AnyObject {
    func start(for decision: RouteDecision) throws
    func rebuild(for decision: RouteDecision) throws
    /// Stops and disposes of the unit (no IO callback runs after it returns). Idempotent.
    func stop()
}

/// The OS audio session, seen from the session logic (`AVAudioSession` in the app).
@MainActor
public protocol AudioSessionDriver: AnyObject {
    /// `.playAndRecord` with `mode`, the category options of plan decision 13, 48 kHz and a 5 ms
    /// IO buffer preferred, then active.
    func activate(mode: SessionMode) throws
    func deactivate()
    func setMode(_ mode: SessionMode) throws
    /// The route policy's decision for the current route.
    func currentDecision() -> RouteDecision
    /// An input port exists now.
    var inputAvailable: Bool { get }
    /// The session's actual latencies and IO buffer to the core (`cc_audio_set_latency`).
    func reportLatency()
}

/// Where the audio device stands while a show runs.
public enum AudioStatus: Sendable, Equatable {
    /// No show: the unit is off and the session inactive.
    case idle
    case running
    /// An interruption (phone call, Siri, another app's audio) holds the session.
    case interrupted
    /// Reactivating failed (iOS refuses it in the background): retried once on the next
    /// foreground, otherwise the "Resume" action.
    case resumeNeeded
}

/// The audio session logic of the app (plan Task 9, `AudioSessionController`): activation,
/// interruptions, route changes and media services resets, and what each one tells the core.
///
/// Rules: keys are released before the unit stops (`audio_interrupted(true)` before the stop on an
/// interruption; `route_changed` and a release before every rebuild), so the core never stays keyed
/// while capture stalls (Review Focus 6). The unit runs the whole show. Whenever the unit is not
/// running during a show the core is told the audio is interrupted (listen-only, keys released),
/// and told it ended once the unit runs again. The core shows an interruption as a missing mic; the
/// UI shows `status` ("Audio interrupted") instead.
@MainActor
public final class AudioSessionCoordinator: ObservableObject {
    @Published public private(set) var status: AudioStatus = .idle
    /// The decision the unit runs (or will run) with.
    @Published public private(set) var decision: RouteDecision?
    /// Whether the scene is in the foreground; set by the app from `scenePhase`.
    public private(set) var isForeground = true

    public var resumeNeeded: Bool { status == .resumeNeeded }

    private let client: ClientControl
    private let engine: AudioEngineControl
    private let session: AudioSessionDriver
    private var micPermission: MicPermission = .undetermined
    private var reportedMic: Bool?
    /// A reactivation failed in the background: try once more on the next foreground.
    private var retryOnForeground = false

    public init(client: ClientControl, engine: AudioEngineControl, session: AudioSessionDriver) {
        self.client = client
        self.engine = engine
        self.session = session
    }

    /// Starts audio for a show. Tells the core whether the mic may be used first (permission
    /// denied: listen-only before the join), then activates the session and starts the unit. If
    /// that fails the show still joins, listen-only, with "Resume" offered.
    ///
    /// Both outcomes are reported (final review I1): a running unit sends `audio_interrupted(false)`,
    /// so an interruption left over from a show that ended during a call never keeps the next show
    /// listen-only; a refused start (a call still holds the session) sends `audio_interrupted(true)`.
    /// The core clears the flag when a show ends and never at the join, so this report, sent before
    /// `JoinFlow` joins, is what the next show starts with.
    public func start(micPermission: MicPermission) {
        self.micPermission = micPermission
        reportedMic = nil
        decision = nil
        updateMic()
        retryOnForeground = false
        do {
            let d = try activate()
            client.routeChanged(route: d.route, lostPrevious: false)
            try engine.start(for: d)
            session.reportLatency()
            client.audioInterrupted(began: false)
            status = .running
        } catch {
            engine.stop()
            client.audioInterrupted(began: true)
            fail()
        }
    }

    /// Stops audio (the show ended): unit off, session inactive.
    public func stop() {
        guard status != .idle else { return }
        engine.stop()
        session.deactivate()
        status = .idle
        retryOnForeground = false
    }

    /// An interruption began: keys released (`audio_interrupted(true)`) before the unit stops.
    public func interruptionBegan() {
        guard status != .idle else { return }
        if status == .running {
            client.audioInterrupted(began: true)
        }
        engine.stop()
        status = .interrupted
        retryOnForeground = false
    }

    /// An interruption ended. Reactivation is tried whether or not iOS says `shouldResume` (an
    /// intercom resumes after a call either way).
    public func interruptionEnded(shouldResume: Bool) {
        guard status == .interrupted || status == .resumeNeeded else { return }
        resume()
    }

    /// The route changed. A lost device (`oldDeviceUnavailable`: headset unplugged, Bluetooth
    /// dropped) is reported with `lostPrevious` before the rebuild; any other change that needs a
    /// new unit releases every key before the rebuild. Changes that keep the decision only update
    /// the reported latency. The route never causes a rejoin.
    public func routeChanged(reason: RouteChangeReason) {
        guard status != .idle else { return }
        updateMic()
        let d = session.currentDecision()
        let lost = reason == .oldDeviceUnavailable
        let changed = lost || reason == .newDeviceAvailable || d != decision
        guard changed else {
            if status == .running {
                session.reportLatency()
            }
            return
        }
        let old = decision
        decision = d
        if lost {
            client.routeChanged(route: d.route, lostPrevious: true)
        } else {
            client.routeChanged(route: d.route, lostPrevious: false)
            client.input(e: .releaseAll)
        }
        guard status == .running else { return }
        do {
            if d.mode != old?.mode {
                try session.setMode(d.mode)
            }
            try engine.rebuild(for: d)
            session.reportLatency()
        } catch {
            engine.stop()
            client.audioInterrupted(began: true)
            fail()
        }
    }

    /// Media services were lost: the unit is dead until the reset that follows. Keys are released
    /// now, so the core never stays keyed with no frames.
    public func mediaServicesLost() {
        guard status == .running else { return }
        client.audioInterrupted(began: true)
        engine.stop()
        status = .interrupted
    }

    /// Media services were reset: every audio object is gone. Keys released, then the whole
    /// session and unit are built again.
    public func mediaServicesReset() {
        guard status != .idle else { return }
        if status == .running {
            client.audioInterrupted(began: true)
        }
        engine.stop()
        status = .interrupted
        resume()
    }

    /// The scene's phase: on becoming active a reactivation that failed in the background is
    /// tried once more.
    ///
    /// An interruption that began is not guaranteed an end event (iOS may suspend the app during a
    /// call, or end it with `.appWasSuspended`): returning to the foreground while interrupted
    /// reactivates once too. A refusal there leaves `resumeNeeded` (the Resume action).
    public func setForeground(_ foreground: Bool) {
        let returning = foreground && !isForeground
        isForeground = foreground
        guard foreground else { return }
        if status == .resumeNeeded, retryOnForeground {
            retryOnForeground = false
            resume()
        } else if status == .interrupted, returning {
            resume()
        }
    }

    /// Reactivates the session and starts the unit (also the "Resume" action).
    public func resume() {
        guard status == .interrupted || status == .resumeNeeded else { return }
        updateMic()
        do {
            let d = try activate()
            try engine.start(for: d)
            session.reportLatency()
            client.audioInterrupted(began: false)
            status = .running
            retryOnForeground = false
        } catch {
            engine.stop()
            fail()
        }
    }

    // MARK: -

    /// Activates the session in the mode of the current route, reports a route the core has not
    /// been told about, and returns the decision.
    private func activate() throws -> RouteDecision {
        let before = session.currentDecision()
        try session.activate(mode: before.mode)
        let d = session.currentDecision()
        if d.mode != before.mode {
            try session.setMode(d.mode)
        }
        if let old = decision, old.route != d.route {
            client.routeChanged(route: d.route, lostPrevious: false)
        }
        decision = d
        return d
    }

    private func fail() {
        status = .resumeNeeded
        retryOnForeground = !isForeground
    }

    /// `set_mic` when the answer changed: permission granted and an input present.
    private func updateMic() {
        let ok = micPermission == .granted && session.inputAvailable
        guard ok != reportedMic else { return }
        reportedMic = ok
        client.setMic(available: ok)
    }
}
