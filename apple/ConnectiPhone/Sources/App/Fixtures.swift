#if DEBUG
import Combine
import ConnectCore
import ConnectKit
import Foundation

/// UI fixtures for the XCUITests and the accessibility audit (Debug builds only): launched with
/// `-fixture <name>` (and optionally `-theme light|dark`, `-fixture-open-link <url>`), the app runs a
/// scripted panel on a `PreviewClient` instead of a `ConnectClient`, with no audio device.
enum Fixture: String {
    /// The mockup's panel: five strips, one with a talker.
    case panelBusy = "panel-busy"
    case panelIdle = "panel-idle"
    /// This member latched on strip 1.
    case panelTalking = "panel-talking"
    /// Microphone permission denied: listen-only, talk keys disabled.
    case panelNoMic = "panel-nomic"
    /// A reconnect whose media could not connect (UDP and every relay blocked).
    case mediaBlocked = "media-blocked"
    /// The audio session refused to activate (an interruption iOS did not end): "Audio
    /// interrupted" with Resume (Resume works).
    case audioInterrupted = "audio-interrupted"

    static let memberName = "Grace Kim"
    static let showName = "Late Night Live"

    var micPermission: MicPermission { self == .panelNoMic ? .denied : .granted }

    var snapshot: PanelSnapshot {
        let busy = self == .panelBusy || self == .mediaBlocked
        let talking = self == .panelTalking
        let mic = self != .panelNoMic
        func strip(
            _ n: UInt32, _ name: String, _ color: String, pct: Double, talk: Bool = true,
            talkers: [String] = [], key: KeyState = .off
        ) -> StripSnapshot {
            StripSnapshot(
                strip: n, channel: UInt16(n), name: name, color: color, talkAllowed: talk,
                canTalk: talk && mic, talk: key, listenAllowed: true, listening: true,
                levelDb: (-60 + pct / 100 * 66).rounded(), talkers: talkers,
                active: !talkers.isEmpty || key != .off, signalFrom: nil, signalFlashing: false,
                signalRefused: false, signalSent: false, canSignal: talk)
        }
        let strips = [
            strip(1, "Production", "#ff8a7a", pct: 90, talkers: busy ? ["Maya Okafor"] : [], key: talking ? .latched : .off),
            strip(2, "Camera", "#f2b552", pct: 80),
            strip(3, "Audio", "#7fd88f", pct: 65),
            strip(4, "Stage", "#4fd6c6", pct: 70, talk: false),
            strip(5, "Director", "#79b8ff", pct: 90),
        ]
        return PanelSnapshot(
            showName: Self.showName, role: "Producer", link: .up, mic: mic ? .ok : .missing, tx: talking,
            strips: strips, calls: [], ringingFrom: nil, feeds: [], publishing: nil, feedBusy: nil,
            ifbs: [], ifbToMe: [], reply: nil, replyOn: .off, showReply: false, allTalkGrant: false,
            allTalk: .off, crew: [], controller: false, tally: nil, killedBy: nil, reload: false)
    }
}

/// A scripted client: keys, listen and level act on the fixture snapshot the way the core's panel
/// model does (a press under 260 ms latches, a press on a latched key unlatches).
final class PreviewClient: ClientControl {
    weak var store: PanelStore?
    private var snapshot: PanelSnapshot
    private var state: ClientState = .stopped(reason: .left)
    private var pressedAt: [UInt16: Date] = [:]
    private var unlatching: Set<UInt16> = []

    init(fixture: Fixture) {
        snapshot = fixture.snapshot
    }

    func emit() {
        store?.onPanel(panel: snapshot)
        store?.onState(state: state)
    }

    private var firstCode: String?

    func joinGuest(code: String, name: String, rejoin: String?) {
        // A second link ("Leave <show>?" then Leave) joins another show.
        if let first = firstCode, first != code {
            snapshot.showName = "Second Show"
        }
        firstCode = firstCode ?? code
        state = .live(path: .direct)
        emit()
    }

    func input(e: PanelInput) {
        switch e {
        case .press(let ch):
            if key(ch) == .latched {
                unlatching.insert(ch)
                setKey(ch, .off)
            } else {
                pressedAt[ch] = Date()
                setKey(ch, .held)
            }
        case .release(let ch):
            if unlatching.remove(ch) != nil { break }
            let t = pressedAt.removeValue(forKey: ch)
            if let t, Date().timeIntervalSince(t) < 0.26 {
                setKey(ch, .latched)
            } else {
                setKey(ch, .off)
            }
        case .latch(let ch):
            setKey(ch, key(ch) == .latched ? .off : .latched)
        case .listen(let ch, let on):
            update(ch) { $0.listening = on }
        case .level(let ch, let db):
            update(ch) { $0.levelDb = db }
        case .releaseAll:
            for s in snapshot.strips { setKey(s.channel, .off) }
        case .releaseMomentary:
            for s in snapshot.strips where s.talk == .held { setKey(s.channel, .off) }
        default:
            break
        }
        emit()
    }

    func setMic(available: Bool) {}
    func setNetwork(kind: NetworkKind) {}
    func networkChanged() {}
    func audioInterrupted(began: Bool) {}
    func routeChanged(route: Route, lostPrevious: Bool) {}

    func leave() {
        for s in snapshot.strips { setKey(s.channel, .off) }
        state = .stopped(reason: .left)
        emit()
    }

    private func key(_ ch: UInt16) -> KeyState {
        snapshot.strips.first { $0.channel == ch }?.talk ?? .off
    }

    private func setKey(_ ch: UInt16, _ k: KeyState) {
        update(ch) { s in
            guard s.canTalk || k == .off else { return }
            s.talk = k
            s.active = k != .off || !s.talkers.isEmpty
        }
    }

    private func update(_ ch: UInt16, _ f: (inout StripSnapshot) -> Void) {
        guard let i = snapshot.strips.firstIndex(where: { $0.channel == ch }) else { return }
        f(&snapshot.strips[i])
    }
}

/// No audio device in fixtures.
final class PreviewEngine: AudioEngineControl {
    func start(for decision: RouteDecision) throws {}
    func rebuild(for decision: RouteDecision) throws {}
    func stop() {}
}

final class PreviewSession: AudioSessionDriver {
    /// The next this many activations are refused.
    var refusals: Int

    init(refusals: Int = 0) {
        self.refusals = refusals
    }

    struct Refused: Error {}

    func activate(mode: SessionMode) throws {
        if refusals > 0 {
            refusals -= 1
            throw Refused()
        }
    }
    func deactivate() {}
    func setMode(_ mode: SessionMode) throws {}
    func currentDecision() -> RouteDecision { .headset }
    var inputAvailable: Bool { true }
    func reportLatency() {}
}

extension AppModel {
    static func fixture(_ f: Fixture) -> AppModel {
        let client = PreviewClient(fixture: f)
        let model = AppModel(
            makeBackend: { origin, store in
                client.store = store
                let audio = AudioSessionCoordinator(client: client, engine: PreviewEngine(),
                    session: PreviewSession(refusals: f == .audioInterrupted ? 1 : 0))
                return Backend(origin: origin, client: client, audio: audio, meter: { 0.4 })
            },
            micPermission: { f.micPermission },
            liveMeter: false,
            monitorNetwork: false,
            defaults: UserDefaults(suiteName: "io.corevideo.connect.fixtures") ?? .standard)
        model.name = Fixture.memberName
        model.linkText = "https://connect.corevideo.io/j#fixturefixturefixture00"
        model.join()
        if f == .mediaBlocked {
            // Live first, then the stop arrives (a reconnect's media timeout).
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) {
                client.setStopped(.mediaBlocked)
            }
        }
        if let s = UserDefaults.standard.string(forKey: "fixture-open-link"), let url = URL(string: s) {
            // As a universal link arriving during the show: once the fixture is live (a slow
            // simulator can take longer than any fixed delay to get there).
            model.debugHooks.append(
                model.store.$state
                    .first { if case .live = $0 { return true } else { return false } }
                    .sink { _ in
                        DispatchQueue.main.asyncAfter(deadline: .now() + 1.0) {
                            MainActor.assumeIsolated { model.open(url) }
                        }
                    })
        }
        return model
    }
}

extension PreviewClient {
    func setStopped(_ reason: StopReason) {
        state = .stopped(reason: reason)
        emit()
    }
}
#endif
