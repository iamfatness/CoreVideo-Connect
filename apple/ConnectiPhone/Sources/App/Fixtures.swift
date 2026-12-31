#if DEBUG
import Combine
import ConnectCore
import ConnectKit
import Foundation

/// UI fixtures for the XCUITests and the accessibility audit (Debug builds only): launched with
/// `-fixture <name>` (and optionally `-theme light|dark`, `-fixture-open-link <url>`,
/// `-reduce-motion YES`, `-fixture-keep-defaults YES`, `-fixture-expect-ear both|left|right`,
/// `-fixture-signal-flash <seconds>`, `-fixture-rebuild-on-press YES` or `-fixture-rebuild-on-second-all-press YES`
/// (and `-fixture-rebuild-delay <s>`), `-fixture-kill-on-all-press YES`,
/// `-fixture-ring-timeout <seconds>`, `-fixture-answer-delay <seconds>`, `-fixture-active-call YES`,
/// `-fixture-second-finger-ifb YES`, `-fixture-end-call-on-press YES`), the
/// app runs a scripted panel on a `PreviewClient` instead of a `ConnectClient`, with no audio
/// device. The fixtures' preferences live in their own defaults suite, cleared at every launch
/// unless `-fixture-keep-defaults YES`. The account fixtures (Task 11: `signin`, `shows-mixed`,
/// `shows-single`, `shows-empty`, `session-expired`, `signed-out-reconnect`, `signed-out-before-live`; with
/// `-fixture-signin failed|cancel`, `-fixture-signin-status failed`, `-fixture-guest-form YES`,
/// `-fixture-open-link <url>`) run
/// a scripted account server, web sign-in and an in-memory session store (never the Keychain).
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
    /// A producer and controller (mockups "Main", "Pad"): Reply to Maya Okafor on Production, All
    /// talk, IFB keys for Alex and Dr. Kemi, two feeds (one without a source), the crew with Mic off
    /// keys, and a call signal from Owen Price on Camera (flashing 3 s, then held).
    case panelPro = "panel-pro"
    /// A camera operator on program (mockup "Main"'s tally bar).
    case panelTallyProgram = "panel-tally-program"
    /// Bound to a tally source with no live data: never a colour.
    case panelTallyNoSignal = "panel-tally-nosignal"
    /// Owen Price killed this member's mic (mockup "Killed").
    case panelKilled = "panel-killed"
    /// Maya Okafor calls this member (mockup "Call").
    case panelRinging = "panel-ringing"
    /// Task 11: no session, the sign-in card (Google signs in as Jo Park, then `shows-mixed`).
    case signIn = "signin"
    /// Jo Park in two orgs (mockup "Shows"): a live show, a scheduled one today, one later that
    /// cannot be joined, an idle one in the other org; the second answer adds "Morning Desk".
    case showsMixed = "shows-mixed"
    /// The same shows in one org: no org names.
    case showsSingle = "shows-single"
    case showsEmpty = "shows-empty"
    /// A stored session the Worker says is gone (`fetch_me` SignedOut).
    case sessionExpired = "session-expired"
    /// Joins the live show, then a reconnect stops with `SignedOut`.
    case signedOutReconnect = "signed-out-reconnect"
    /// Joins the live show; the placement is refused as signed out before it is live.
    case signedOutBeforeLive = "signed-out-before-live"

    static let memberName = "Grace Kim"
    static let showName = "Late Night Live"
    static let suite = "io.corevideo.connect.fixtures"

    var micPermission: MicPermission { self == .panelNoMic ? .denied : .granted }

    /// The account fixtures start on the sign-in card or Your shows (no guest join).
    var isAccount: Bool {
        [.signIn, .showsMixed, .showsSingle, .showsEmpty, .sessionExpired, .signedOutReconnect, .signedOutBeforeLive]
            .contains(self)
    }

    /// The account fixtures that start with a stored session.
    var signedIn: Bool { isAccount && self != .signIn }

    static let personName = "Jo Park"

    /// A finished probe run (Task 12): `-fixture-probe-report YES` shows it on the Probe sheet, and
    /// the preview client's Stop returns it.
    static let probeReport = ProbeReport(
        emittedNodeMs: (0..<150).map { 500 + 2000 * Double($0) },
        heardNodeMs: (0..<148).map { 1500 + 2000 * Double($0) + 41.5 },
        rttMsP50: 0.6, inputLatencyMs: 2.9, outputLatencyMs: 3.4, ioBufferMs: 5.3,
        route: "headset", network: "wired", mediaPath: "direct",
        jitterTargetMsP95: 10, underruns: 0, seconds: 300)
    static let showNames = ["h1": "Harbour Lights Live", "h2": "Late Night Briefing"]

    /// How long a received call signal flashes (the core's `SIGNAL_FLASH_MS`, or
    /// `-fixture-signal-flash <seconds>`) and a controller's kill shows (`KILL_SHOWN_MS`).
    static var signalFlash: TimeInterval {
        let s = UserDefaults.standard.double(forKey: "fixture-signal-flash")
        return s > 0 ? s : 3
    }
    static let killShown: TimeInterval = 3

    var snapshot: PanelSnapshot {
        let busy = [.panelBusy, .mediaBlocked, .panelPro, .panelTallyProgram].contains(self)
        let talking = self == .panelTalking
        let mic = self != .panelNoMic
        let pro = self == .panelPro
        func strip(
            _ n: UInt32, _ name: String, _ color: String, pct: Double, talk: Bool = true,
            talkers: [String] = [], key: KeyState = .off, signal: String? = nil
        ) -> StripSnapshot {
            StripSnapshot(
                strip: n, channel: UInt16(n), name: name, color: color, talkAllowed: talk,
                canTalk: talk && mic, talk: key, listenAllowed: true, listening: true,
                levelDb: (-60 + pct / 100 * 66).rounded(), talkers: talkers,
                active: !talkers.isEmpty || key != .off, signalFrom: signal, signalFlashing: signal != nil,
                signalRefused: false, signalSent: false, canSignal: talk)
        }
        let strips = [
            strip(1, "Production", "#ff8a7a", pct: 90, talkers: busy ? ["Maya Okafor"] : [], key: talking ? .latched : .off),
            strip(2, "Camera", "#f2b552", pct: 80, signal: pro ? "Owen Price" : nil),
            strip(3, "Audio", "#7fd88f", pct: 65),
            strip(4, "Stage", "#4fd6c6", pct: 70, talk: false),
            strip(5, "Director", "#79b8ff", pct: 90),
        ]
        var s = PanelSnapshot(
            showName: Self.showName, role: "Producer", link: .up, mic: mic ? .ok : .missing, tx: talking,
            strips: strips, calls: [], ringingFrom: nil, feeds: [], publishing: nil, feedBusy: nil,
            ifbs: [], ifbToMe: [], reply: nil, replyOn: .off, showReply: false, allTalkGrant: false,
            allTalk: .off, crew: [], controller: false, tally: nil, killedBy: nil, reload: false)
        let crew = [
            CrewSnapshot(session: 11, name: "Maya Okafor", talking: busy, micKilled: false),
            CrewSnapshot(session: 12, name: "Owen Price", talking: false, micKilled: false),
            CrewSnapshot(session: 13, name: "Ben Carter", talking: false, micKilled: false),
            CrewSnapshot(session: 14, name: "Iris Novak", talking: false, micKilled: false),
        ]
        switch self {
        case .panelPro:
            s.feeds = [
                FeedSnapshot(feed: 1, name: "Program", color: "#c39cf5", listening: true, levelDb: -27, pan: 0, live: true),
                FeedSnapshot(feed: 2, name: "Clean feed", color: "#4fd6c6", listening: true, levelDb: -27, pan: 0, live: false),
            ]
            s.ifbs = [
                IfbKeySnapshot(ifb: 1, name: "Host", talent: "Alex", key: .off, busy: false),
                IfbKeySnapshot(ifb: 2, name: "Guest", talent: "Dr. Kemi", key: .off, busy: false),
            ]
            s.reply = ReplySnapshot(who: "Maya Okafor", what: "Production", color: "#ff8a7a", enabled: true)
            s.showReply = true
            s.allTalkGrant = true
            s.crew = crew
            s.controller = true
        case .panelTallyProgram, .panelTallyNoSignal:
            s.role = "Camera"
            s.tally = self == .panelTallyProgram ? .program : .noSignal
            s.crew = crew
        case .panelKilled:
            s.killedBy = "Owen Price"
            s.showReply = true
            s.allTalkGrant = true
            s.crew = crew
        case .panelRinging:
            s.calls = [
                CallSnapshot(call: 7, peer: 11, peerName: "Maya Okafor", dir: .`in`, state: .ringing, answering: false, key: .off)
            ]
            s.ringingFrom = "Maya Okafor"
            s.showReply = true
            s.crew = crew
        default:
            break
        }
        return s
    }
}

/// A scripted client: every `PanelInput` acts on the fixture snapshot the way the core's panel
/// model does (a press under 260 ms latches a talk, reply or call key and a press unlatches it; IFB
/// and All talk are hold only, latched only by their latch input; Reply binds at the press; any
/// press clears the mic-killed bar; talking on a channel acknowledges its call signal).
final class PreviewClient: ClientControl {
    weak var store: PanelStore?
    private let fixture: Fixture
    private var snapshot: PanelSnapshot
    private var state: ClientState = .stopped(reason: .left)
    private var pressedAt: [String: Date] = [:]
    private var unlatching: Set<String> = []
    /// The channel the reply press holds.
    private var replyHeld: UInt16?
    private var replyMoved = false
    private var ear: Ear?
    private var firstCode: String?
    /// `-fixture-rebuild-on-press`: called 0.7 s after the first talk press (the model rebuilds the
    /// panel's layout while the key is held); `-fixture-rebuild-on-second-all-press`: the same, after
    /// the second All talk press. `-fixture-rebuild-delay <s>` sets the delay.
    var onFirstPress: (() -> Void)?
    private var pressedOnce = false
    private var allPresses = 0
    private let defaults = UserDefaults.standard

    init(fixture: Fixture) {
        self.fixture = fixture
        snapshot = fixture.snapshot
    }

    /// Rebuilds the panel `-fixture-rebuild-delay` seconds from now (default 0.7 s).
    private func rebuildSoon() {
        let d = defaults.double(forKey: "fixture-rebuild-delay")
        DispatchQueue.main.asyncAfter(deadline: .now() + (d > 0 ? d : 0.7)) { [weak self] in
            self?.onFirstPress?()
        }
    }

    func emit() {
        store?.onPanel(panel: snapshot)
        store?.onState(state: state)
    }

    func joinGuest(code: String, name: String, rejoin: String?) {
        // `-fixture-expect-ear`: the join is refused unless that ear reached the client first.
        if let want = UserDefaults.standard.string(forKey: "fixture-expect-ear"), Ear(stored: want) != ear {
            state = .stopped(reason: .serverError)
            emit()
            return
        }
        // A second link ("Leave <show>?" then Leave) joins another show.
        if let first = firstCode, first != code {
            snapshot.showName = "Second Show"
        }
        firstCode = firstCode ?? code
        // `-fixture-active-call`: a call with Maya Okafor is already active.
        if defaults.bool(forKey: "fixture-active-call"), snapshot.calls.isEmpty {
            snapshot.calls = [
                CallSnapshot(call: 8, peer: 11, peerName: "Maya Okafor", dir: .`in`, state: .active, answering: false, key: .off)
            ]
        }
        state = .live(path: .direct)
        emit()
        if snapshot.strips.contains(where: { $0.signalFlashing }) {
            after(Fixture.signalFlash) { c in
                for i in c.snapshot.strips.indices { c.snapshot.strips[i].signalFlashing = false }
            }
        }
        // `-fixture-ring-timeout`: the core's ring timeout (it stops the tone; the call still rings).
        let ringTimeout = defaults.double(forKey: "fixture-ring-timeout")
        if ringTimeout > 0, snapshot.ringingFrom != nil {
            after(ringTimeout) { c in c.snapshot.ringingFrom = nil }
        }
    }

    func joinSignedIn(appSession: String, show: String) {
        if fixture == .signedOutBeforeLive {
            // The placement answers 401: never live.
            state = .placing
            emit()
            after(0.5) { c in c.state = .stopped(reason: .signedOut) }
            return
        }
        snapshot.showName = Fixture.showNames[show] ?? show
        state = .live(path: .direct)
        emit()
        if fixture == .signedOutReconnect {
            // The link drops; the reconnect's placement answers 401.
            after(1.0) { c in c.state = .reconnecting(attempt: 1) }
            after(2.0) { c in c.state = .stopped(reason: .signedOut) }
        }
    }

    func input(e: PanelInput) {
        switch e {
        case .press(let ch):
            touched()
            ack(ch)
            pressKey("c\(ch)", key(ch)) { self.setKey(ch, $0) }
            if !pressedOnce, defaults.bool(forKey: "fixture-rebuild-on-press") {
                pressedOnce = true
                rebuildSoon()
            }
        case .release(let ch):
            releaseKey("c\(ch)", key(ch)) { self.setKey(ch, $0) }
        case .latch(let ch):
            touched()
            ack(ch)
            setKey(ch, key(ch) == .latched ? .off : .latched)
        case .listen(let ch, let on):
            update(ch) { $0.listening = on }
        case .level(let ch, let db):
            update(ch) { $0.levelDb = db }
        case .releaseAll:
            allOff()
        case .releaseMomentary:
            for s in snapshot.strips where s.talk == .held { setKey(s.channel, .off) }
            for i in snapshot.ifbs.indices where snapshot.ifbs[i].key == .held { snapshot.ifbs[i].key = .off }
            if snapshot.allTalk == .held { snapshot.allTalk = .off }
            for i in snapshot.calls.indices where snapshot.calls[i].key == .held { snapshot.calls[i].key = .off }
            pressedAt.removeAll()
            replyHeld = nil
            snapshot.replyOn = .off
        case .replyPress:
            replyPress()
        case .replyRelease:
            if let ch = replyHeld {
                replyHeld = nil
                releaseKey("c\(ch)", key(ch)) { self.setKey(ch, $0) }
            }
            snapshot.replyOn = .off
        case .allPress:
            allPresses += 1
            if allPresses == 2, defaults.bool(forKey: "fixture-rebuild-on-second-all-press") {
                rebuildSoon()
            }
            if snapshot.allTalk == .latched {
                snapshot.allTalk = .off
            } else if canKey && snapshot.allTalkGrant && snapshot.allTalk == .off {
                snapshot.allTalk = .held
                touched()
                // `-fixture-kill-on-all-press`: a controller kills this mic 0.5 s into the hold (the
                // core's MicKilled: every key off, the bar until the next press).
                if defaults.bool(forKey: "fixture-kill-on-all-press") {
                    after(0.5) { c in
                        c.allOff()
                        c.snapshot.killedBy = "Owen Price"
                    }
                }
            }
        case .allRelease:
            if snapshot.allTalk == .held { snapshot.allTalk = .off }
        case .allLatch:
            if snapshot.allTalk == .latched {
                snapshot.allTalk = .off
            } else if canKey && snapshot.allTalkGrant {
                snapshot.allTalk = .latched
                touched()
            }
        case .ifbPress(let id):
            guard canKey, let i = snapshot.ifbs.firstIndex(where: { $0.ifb == id }) else { break }
            snapshot.ifbs[i].key = snapshot.ifbs[i].key == .latched ? .off : .held
            touched()
        case .ifbRelease(let id):
            if let i = snapshot.ifbs.firstIndex(where: { $0.ifb == id }), snapshot.ifbs[i].key == .held {
                snapshot.ifbs[i].key = .off
            }
        case .ifbLatch(let id):
            guard let i = snapshot.ifbs.firstIndex(where: { $0.ifb == id }) else { break }
            if snapshot.ifbs[i].key == .latched {
                snapshot.ifbs[i].key = .off
            } else if canKey {
                snapshot.ifbs[i].key = .latched
                touched()
            }
        case .callAnswer(let id):
            guard let i = snapshot.calls.firstIndex(where: { $0.call == id }) else { break }
            snapshot.calls[i].answering = true
            snapshot.ringingFrom = nil
            let delay = defaults.double(forKey: "fixture-answer-delay")
            after(delay > 0 ? delay : 0.3) { c in
                if let j = c.snapshot.calls.firstIndex(where: { $0.call == id }) {
                    c.snapshot.calls[j].state = .active
                    c.snapshot.calls[j].answering = false
                }
            }
        case .callEnd(let id):
            snapshot.calls.removeAll { $0.call == id }
            snapshot.ringingFrom = nil
        case .callStart(let to):
            guard !snapshot.calls.contains(where: { $0.peer == to }),
                let peer = snapshot.crew.first(where: { $0.session == to })
            else { break }
            snapshot.calls.append(
                CallSnapshot(call: 100 + to, peer: to, peerName: peer.name, dir: .out, state: .ringing, answering: false, key: .off))
        case .callPress(let id):
            guard snapshot.mic == .ok, let i = snapshot.calls.firstIndex(where: { $0.call == id && $0.state == .active })
            else { break }
            touched()
            pressKey("k\(id)", snapshot.calls[i].key) { k in self.updateCall(id) { $0.key = k } }
            // `-fixture-second-finger-ifb`: another finger holds IFB 1 (momentary) while this call
            // key is held. `-fixture-end-call-on-press`: the node ends the call 0.5 s into the hold.
            if defaults.bool(forKey: "fixture-second-finger-ifb"), !snapshot.ifbs.isEmpty {
                snapshot.ifbs[0].key = .held
            }
            if defaults.bool(forKey: "fixture-end-call-on-press") {
                after(0.5) { c in c.snapshot.calls.removeAll { $0.call == id } }
            }
        case .callRelease(let id):
            guard let i = snapshot.calls.firstIndex(where: { $0.call == id }) else { break }
            releaseKey("k\(id)", snapshot.calls[i].key) { k in self.updateCall(id) { $0.key = k } }
        case .feedListen(let id, let on):
            if let i = snapshot.feeds.firstIndex(where: { $0.feed == id }) { snapshot.feeds[i].listening = on }
        case .feedLevel(let id, let db):
            if let i = snapshot.feeds.firstIndex(where: { $0.feed == id }) {
                snapshot.feeds[i].levelDb = min(max(db, Level.minDb), Level.maxDb)
            }
        case .signalAck(let ch):
            ack(ch)
        case .callSignal(let ch):
            update(ch) {
                $0.signalSent = true
                $0.canSignal = false
            }
            after(Fixture.signalFlash) { c in
                c.update(ch) {
                    $0.signalSent = false
                    $0.canSignal = $0.talkAllowed
                }
            }
        case .micKill(let session):
            guard snapshot.controller, let i = snapshot.crew.firstIndex(where: { $0.session == session }) else { break }
            snapshot.crew[i].micKilled = true
            after(Fixture.killShown) { c in
                if let j = c.snapshot.crew.firstIndex(where: { $0.session == session }) {
                    c.snapshot.crew[j].micKilled = false
                }
            }
        case .killDismiss:
            touched()
        case .cancel(let ch):
            // The core's Cancel: this key off if momentary, never latched; nothing else.
            if key(ch) == .held { setKey(ch, .off) }
            pressedAt["c\(ch)"] = nil
        case .callCancel(let id):
            updateCall(id) { if $0.key == .held { $0.key = .off } }
            pressedAt["k\(id)"] = nil
        case .replyCancel:
            if let ch = replyHeld {
                replyHeld = nil
                if key(ch) == .held { setKey(ch, .off) }
                pressedAt["c\(ch)"] = nil
            }
            snapshot.replyOn = .off
        default:
            break
        }
        snapshot.tx = anyKeyOn
        emit()
    }

    func setMic(available: Bool) {}
    func setEar(ear: Ear) { self.ear = ear }
    func setSidetoneDb(db: Float?) {}
    func setNetwork(kind: NetworkKind) {}
    func networkChanged() {}
    func audioInterrupted(began: Bool) {}
    func routeChanged(route: Route, lostPrevious: Bool) {}

    func leave() {
        allOff()
        probeRunning = false
        state = .stopped(reason: .left)
        emit()
    }

    /// Probe mode as the core runs it: every key off, then only the probe's channel latched; Stop
    /// lets go and returns the fixture's report.
    private var probeRunning = false

    func probeStart(talkChannel: UInt16?) {
        guard case .live = state, !probeRunning else { return }
        probeRunning = true
        allOff()
        if let ch = talkChannel {
            setKey(ch, .latched)
        }
        snapshot.tx = anyKeyOn
        emit()
    }

    func probeStop() -> ProbeReport? {
        guard probeRunning else { return nil }
        probeRunning = false
        allOff()
        snapshot.tx = anyKeyOn
        emit()
        return Fixture.probeReport
    }

    // MARK: -

    private var canKey: Bool { snapshot.mic == .ok && snapshot.link == .up }

    private var anyKeyOn: Bool {
        snapshot.strips.contains { $0.talk != .off } || snapshot.ifbs.contains { $0.key != .off }
            || snapshot.allTalk != .off || snapshot.calls.contains { $0.key != .off }
    }

    private func replyPress() {
        guard replyHeld == nil, let r = snapshot.reply,
            let s = snapshot.strips.first(where: { $0.name == r.what }), s.canTalk, s.talk == .off
        else { return }
        touched()
        ack(s.channel)
        pressedAt["c\(s.channel)"] = Date()
        setKey(s.channel, .held)
        replyHeld = s.channel
        snapshot.replyOn = .held
        // panel-pro: the first press sees the target move (someone else talks to this member).
        if fixture == .panelPro && !replyMoved {
            replyMoved = true
            after(0.3) { c in
                c.snapshot.reply = ReplySnapshot(who: "Owen Price", what: "Director", color: "#79b8ff", enabled: true)
            }
        }
    }

    /// A press: unlatches a latched key, else holds it (the release decides tap or hold).
    private func pressKey(_ id: String, _ cur: KeyState, _ set: (KeyState) -> Void) {
        if cur == .latched {
            unlatching.insert(id)
            set(.off)
        } else {
            pressedAt[id] = Date()
            set(.held)
        }
    }

    /// A release: nothing after an unlatch; a press under 260 ms latches; a hold goes off.
    private func releaseKey(_ id: String, _ cur: KeyState, _ set: (KeyState) -> Void) {
        if unlatching.remove(id) != nil { return }
        guard cur == .held else { return }
        let t = pressedAt.removeValue(forKey: id)
        if let t, Date().timeIntervalSince(t) < 0.26 {
            set(.latched)
        } else {
            set(.off)
        }
    }

    private func touched() {
        snapshot.killedBy = nil
    }

    private func ack(_ ch: UInt16) {
        update(ch) {
            $0.signalFrom = nil
            $0.signalFlashing = false
        }
    }

    private func allOff() {
        for s in snapshot.strips { setKey(s.channel, .off) }
        for i in snapshot.ifbs.indices { snapshot.ifbs[i].key = .off }
        for i in snapshot.calls.indices { snapshot.calls[i].key = .off }
        snapshot.allTalk = .off
        snapshot.replyOn = .off
        replyHeld = nil
    }

    private func after(_ seconds: TimeInterval, _ f: @escaping (PreviewClient) -> Void) {
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds) { [weak self] in
            guard let self else { return }
            f(self)
            self.emit()
        }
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

    private func updateCall(_ id: UInt32, _ f: (inout CallSnapshot) -> Void) {
        guard let i = snapshot.calls.firstIndex(where: { $0.call == id }) else { return }
        f(&snapshot.calls[i])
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

/// A device with a torch (the simulator has none): lit or not is all there is.
@MainActor
final class PreviewTorch: TorchControl {
    private(set) var lit = false
    var available: Bool { true }
    func flash(on: Bool) { lit = on }
}

/// The account fixtures' Worker: `redeem_app_code`, `fetch_me` and `sign_out` answered from the
/// fixture (no network).
final class FixtureAccountServer: @unchecked Sendable {
    private let fixture: Fixture
    private let lock = NSLock()
    private var fetches = 0

    init(_ fixture: Fixture) {
        self.fixture = fixture
    }

    var api: AccountAPI {
        AccountAPI(
            redeem: { _, _, _ in
                AppSession(
                    session: "fixture-app-session", personName: Fixture.personName,
                    expiresAt: UInt64(Date().timeIntervalSince1970) + 7 * 86400)
            },
            fetchMe: { _, _ in try self.me() },
            signOut: { _, _ in })
    }

    private func me() throws -> Me {
        if fixture == .sessionExpired { throw AccountError.SignedOut }
        lock.lock()
        fetches += 1
        let n = fetches
        lock.unlock()
        let multi = fixture != .showsSingle
        let org2 = multi ? "Riverside Arts" : "Harbour Lights"
        let cal = Calendar.current
        let today = cal.startOfDay(for: Date())
        func at(_ day: Int, _ hours: Double) -> Int64 {
            let d = cal.date(byAdding: .day, value: day, to: today) ?? today
            return Int64(d.timeIntervalSince1970 + hours * 3600)
        }
        guard fixture != .showsEmpty else {
            return Me(personName: Fixture.personName, multiOrg: false, shows: [])
        }
        var shows = [
            MeShow(id: "h1", name: "Harbour Lights Live", orgName: "Harbour Lights", state: .live, startsAt: nil, joinable: true),
            MeShow(id: "h2", name: "Late Night Briefing", orgName: "Harbour Lights", state: .scheduled, startsAt: at(0, 21.5), joinable: true),
            MeShow(id: "h3", name: "Sunday Matinee", orgName: "Harbour Lights", state: .scheduled, startsAt: at(3, 15), joinable: false),
            MeShow(id: "r1", name: "Rehearsal Room", orgName: org2, state: .idle, startsAt: nil, joinable: false),
        ]
        if n >= 2 && fixture == .showsMixed {
            shows.append(
                MeShow(id: "m1", name: "Morning Desk", orgName: org2, state: .scheduled, startsAt: at(1, 7), joinable: false))
        }
        return Me(personName: Fixture.personName, multiOrg: multi, shows: shows)
    }
}

/// The account fixtures' session store: in memory, never the Keychain.
final class FixtureSecretStore: SecretStore, @unchecked Sendable {
    private let lock = NSLock()
    private var items: [String: String] = [:]

    func set(_ value: String, account: String) throws {
        lock.lock()
        items[account] = value
        lock.unlock()
    }

    func get(account: String) throws -> String? {
        lock.lock()
        defer { lock.unlock() }
        return items[account]
    }

    func delete(account: String) throws {
        lock.lock()
        items[account] = nil
        lock.unlock()
    }
}

/// The system sign-in sheet in fixtures: the round trip completes with this sign-in's state
/// (`-fixture-signin failed`: `error=failed`; `cancel`: the person closed it).
@MainActor
final class PreviewWebAuthenticator: WebAuthenticating {
    func authenticate(url: URL, callbackHost: String, callbackPath: String) async throws -> URL {
        let d = UserDefaults.standard
        let mode = d.string(forKey: "fixture-signin") ?? d.string(forKey: "fixture-signin-status")
        try? await Task.sleep(for: .milliseconds(300))
        if mode == "cancel" { throw AppSignInError.cancelled }
        let state =
            URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems?.first { $0.name == "app_state" }?.value ?? ""
        let base = "https://\(callbackHost)\(callbackPath)"
        if mode == "failed" {
            return URL(string: "\(base)?error=failed&state=\(state)")!
        }
        return URL(string: "\(base)?code=\(String(repeating: "f", count: 43))&state=\(state)")!
    }
}

extension AppModel {
    static func fixture(_ f: Fixture) -> AppModel {
        if !UserDefaults.standard.bool(forKey: "fixture-keep-defaults") {
            UserDefaults().removePersistentDomain(forName: Fixture.suite)
        }
        let secrets = FixtureSecretStore()
        if f.signedIn {
            try? SessionStore(secrets).save(
                AppSession(
                    session: "fixture-app-session", personName: Fixture.personName,
                    expiresAt: UInt64(Date().timeIntervalSince1970) + 7 * 86400))
        }
        let account = Account(
            signIn: AppSignIn(web: PreviewWebAuthenticator(), api: FixtureAccountServer(f).api, store: secrets))
        let client = PreviewClient(fixture: f)
        let model = AppModel(
            account: account,
            makeBackend: { origin, store in
                client.store = store
                let audio = AudioSessionCoordinator(client: client, engine: PreviewEngine(),
                    session: PreviewSession(refusals: f == .audioInterrupted ? 1 : 0))
                return Backend(origin: origin, client: client, audio: audio, meter: { 0.4 })
            },
            micPermission: { f.micPermission },
            liveMeter: false,
            monitorNetwork: false,
            defaults: UserDefaults(suiteName: Fixture.suite) ?? .standard,
            torch: PreviewTorch())
        client.onFirstPress = { [weak model] in
            MainActor.assumeIsolated { model?.layoutGeneration += 1 }
        }
        if f.isAccount {
            accountFixture(f, model)
            return model
        }
        model.name = Fixture.memberName
        model.linkText = "https://connect.corevideo.io/j#fixturefixturefixture00"
        if UserDefaults.standard.bool(forKey: "fixture-probe-report") {
            model.probeReport = Fixture.probeReport
        }
        model.joinFromSignIn()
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

extension AppModel {
    /// The account fixtures' start: `signed-out-reconnect` joins the live show once Your shows has
    /// it; `-fixture-signin-status failed` signs in (and fails) at launch; `-fixture-open-link` opens
    /// its URL a second after launch.
    fileprivate static func accountFixture(_ f: Fixture, _ model: AppModel) {
        if f == .signedOutReconnect || f == .signedOutBeforeLive {
            model.debugHooks.append(
                model.account.$me
                    .compactMap { me in me?.shows.first(where: { $0.state == .live }) }
                    .first()
                    .sink { show in
                        DispatchQueue.main.async {
                            MainActor.assumeIsolated { model.joinSignedIn(show) }
                        }
                    })
        }
        if UserDefaults.standard.bool(forKey: "fixture-guest-form") {
            model.guestForm = true
        }
        if UserDefaults.standard.string(forKey: "fixture-signin-status") == "failed" {
            Task { @MainActor in await model.account.signIn(.google) }
        }
        if let s = UserDefaults.standard.string(forKey: "fixture-open-link"), let url = URL(string: s) {
            DispatchQueue.main.asyncAfter(deadline: .now() + 1.0) {
                MainActor.assumeIsolated { model.open(url) }
            }
        }
    }
}

extension PreviewClient {
    func setStopped(_ reason: StopReason) {
        state = .stopped(reason: reason)
        emit()
    }
}
#endif
