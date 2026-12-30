import ConnectCore
import Foundation

@testable import ConnectKit

/// One ordered log for every fake, so a test can check what happened before what.
@MainActor
final class CallLog {
    private(set) var entries: [String] = []

    func add(_ e: String) { entries.append(e) }

    func index(_ e: String) -> Int? { entries.firstIndex(of: e) }

    func count(_ e: String) -> Int { entries.filter { $0 == e }.count }

    func clear() { entries.removeAll() }
}

/// The client side of the fakes. Called on the main thread only (the tests are main actor).
final class FakeClient: ClientControl {
    let log: CallLog

    init(log: CallLog) { self.log = log }

    private func add(_ e: String) {
        MainActor.assumeIsolated { log.add(e) }
    }

    func joinGuest(code: String, name: String, rejoin: String?) { add("join(\(code),\(name),\(rejoin ?? "-"))") }
    func joinSignedIn(appSession: String, show: String) { add("joinSignedIn(\(appSession),\(show))") }
    func input(e: PanelInput) { add("input(\(e))") }
    func setMic(available: Bool) { add("mic(\(available))") }
    func setEar(ear: Ear) { add("ear(\(ear))") }
    func setSidetoneDb(db: Float?) { add("sidetone(\(db.map { "\($0)" } ?? "off"))") }
    func setNetwork(kind: NetworkKind) { add("network(\(kind))") }
    func networkChanged() { add("networkChanged") }
    func audioInterrupted(began: Bool) { add("interrupted(\(began))") }
    func routeChanged(route: Route, lostPrevious: Bool) { add("route(\(route),\(lostPrevious))") }
    func leave() { add("leave") }
    func probeStart(talkChannel: UInt16?) { add("probeStart(\(talkChannel.map { "\($0)" } ?? "-"))") }
    func probeStop() -> ProbeReport? {
        add("probeStop")
        return nil
    }
}

@MainActor
final class FakeEngine: AudioEngineControl {
    let log: CallLog
    var failStarts = 0

    init(log: CallLog) { self.log = log }

    struct Refused: Error {}

    func start(for decision: RouteDecision) throws {
        if failStarts > 0 {
            failStarts -= 1
            log.add("engine.start.failed")
            throw Refused()
        }
        log.add("engine.start(\(decision.route))")
    }

    func rebuild(for decision: RouteDecision) throws {
        log.add("engine.rebuild(\(decision.route),\(decision.voiceProcessing))")
    }

    func stop() { log.add("engine.stop") }
}

@MainActor
final class FakeSession: AudioSessionDriver {
    let log: CallLog
    var decision: RouteDecision = .headset
    var inputAvailable = true
    /// The next this many activations throw (iOS refusing reactivation in the background).
    var failActivations = 0

    init(log: CallLog) { self.log = log }

    struct Refused: Error {}

    func activate(mode: SessionMode) throws {
        if failActivations > 0 {
            failActivations -= 1
            log.add("session.activate.failed")
            throw Refused()
        }
        log.add("session.activate")
    }

    func deactivate() { log.add("session.deactivate") }
    func setMode(_ mode: SessionMode) throws { log.add("session.mode(\(mode))") }
    func currentDecision() -> RouteDecision { decision }
    func reportLatency() { log.add("session.latency") }
}

@MainActor
struct Rig {
    let log = CallLog()
    let client: FakeClient
    let engine: FakeEngine
    let session: FakeSession
    let audio: AudioSessionCoordinator

    init(decision: RouteDecision = .headset) {
        client = FakeClient(log: log)
        engine = FakeEngine(log: log)
        session = FakeSession(log: log)
        session.decision = decision
        audio = AudioSessionCoordinator(client: client, engine: engine, session: session)
    }
}
