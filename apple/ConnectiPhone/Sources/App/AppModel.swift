import AVFoundation
import Combine
import ConnectCore
import ConnectKit
import CryptoKit
import Foundation
import Network
import SwiftUI
import UIKit

/// The client and audio for one Connect origin. One `ConnectClient` per origin (the production
/// origin in Release; Debug may join a LAN lab origin too).
@MainActor
struct Backend {
    let origin: URL
    let client: ClientControl
    let audio: AudioSessionCoordinator
    /// The mic meter: the input peak (0...1) since the previous read.
    let meter: () -> Float
}

/// What the current join is: a guest link with the guest's name, or a signed-in show.
enum JoinTarget: Equatable {
    case guest(GuestLink, name: String)
    case signedIn(show: String)
}

/// The app: one panel store, the backend, the account (sign-in, Your shows), the guest link and
/// name, universal links, the network path, the scene phase.
@MainActor
final class AppModel: ObservableObject {
    struct LeavePrompt: Identifiable {
        let id = UUID()
        let show: String
        let link: GuestLink
    }

    let store = PanelStore()
    /// The signed-in person: the sign-in card or Your shows.
    let account: Account

    @Published var linkText = ""
    @Published var name: String {
        didSet { defaults.set(name, forKey: Self.nameKey) }
    }
    @Published private(set) var audioStatus: AudioStatus = .idle
    /// The current join reached Live (a later stop shows on the panel, not the join screen).
    @Published private(set) var everLive = false
    /// Waiting for the microphone permission answer before joining.
    @Published private(set) var joinPending = false
    /// The pasted or opened link is not a guest link this build accepts.
    @Published private(set) var linkRefused = false
    /// "Leave <show>?" for a universal link opened during a show.
    @Published var leavePrompt: LeavePrompt?
    /// The guest join (link, name, JOIN) is on screen instead of the sign-in card or Your shows.
    @Published var guestForm = false
    /// The show a signed-in Join is in flight for (every Join is disabled meanwhile), until the join
    /// is live or stops.
    @Published private(set) var joiningShow: String?
    /// The Comms ear (`connect.ear`, the web's key): to the core at once and before every join.
    @Published var ear: Ear {
        didSet {
            CommsPrefs.setEar(ear, defaults)
            backend?.client.setEar(ear: ear)
        }
    }
    /// Sidetone in dB, nil = off (`connect.sidetone`).
    @Published var sidetoneDb: Float? {
        didSet {
            CommsPrefs.setSidetoneDb(sidetoneDb, defaults)
            backend?.client.setSidetoneDb(db: sidetoneDb)
        }
    }
    /// The tally torch is switched on (`connect.torch`, off by default).
    @Published var torchEnabled: Bool {
        didSet {
            CommsPrefs.setTorch(torchEnabled, defaults)
            updateTorch()
        }
    }
    /// The torch is lit now.
    @Published private(set) var torchLit = false
    /// The latency probe (Task 12): running, its talk channel (nil = Off), the last run's report.
    @Published private(set) var probing = false
    @Published var probeChannel: UInt16?
    @Published var probeReport: ProbeReport?
    private var probeChannelSet = false
    /// The panel's identity: bumped only by the Debug fixture `-fixture-rebuild-on-press` to rebuild
    /// the layout mid-hold, as a rotation or a Split View resize does (always 0 in a show).
    @Published var layoutGeneration = 0
    let torch: TorchControl

    /// The mic meter reads the IO thread's peak (false in UI fixtures: a fixed level, so the UI
    /// stays idle for XCUITest).
    let liveMeter: Bool

    private(set) var backend: Backend?
    private(set) var target: JoinTarget?
    /// A link to join once the current show has been left.
    private var afterLeave: GuestLink?
    private var subscriptions: Set<AnyCancellable> = []
    #if DEBUG
    /// UI fixture hooks (Fixtures.swift).
    var debugHooks: [AnyCancellable] = []
    #endif
    private var audioSubscription: AnyCancellable?
    private var network = NetworkPathPolicy()
    private var monitor: NWPathMonitor?
    private let makeBackend: @MainActor (URL, PanelStore) -> Backend
    private let micPermission: @MainActor () async -> MicPermission
    private let rejoins = RejoinStore()
    private let allowAnyHTTPSOrigin: Bool
    private let defaults: UserDefaults
    private var foreground = true
    /// The tally the torch follows (nil when unbound or not in a show).
    private var tally: Tally?

    private static let nameKey = "guestName"

    init(
        account: Account,
        makeBackend: @escaping @MainActor (URL, PanelStore) -> Backend,
        micPermission: @escaping @MainActor () async -> MicPermission,
        liveMeter: Bool = true,
        monitorNetwork: Bool = true,
        defaults: UserDefaults = .standard,
        torch: TorchControl? = nil
    ) {
        self.account = account
        self.makeBackend = makeBackend
        self.micPermission = micPermission
        self.liveMeter = liveMeter
        self.defaults = defaults
        self.torch = torch ?? Torch()
        name = defaults.string(forKey: Self.nameKey) ?? ""
        ear = CommsPrefs.ear(defaults)
        sidetoneDb = CommsPrefs.sidetoneDb(defaults)
        torchEnabled = CommsPrefs.torch(defaults)
        #if DEBUG
        allowAnyHTTPSOrigin = true
        #else
        allowAnyHTTPSOrigin = false
        #endif
        store.rejoinHandler = { [rejoins] code, rejoin in rejoins.set(code: code, rejoin: rejoin) }
        store.$state
            .sink { [weak self] s in self?.stateChanged(s) }
            .store(in: &subscriptions)
        store.$panel
            .sink { [weak self] p in
                self?.tally = p?.tally
                self?.updateTorch()
            }
            .store(in: &subscriptions)
        if monitorNetwork {
            startNetworkMonitor()
        }
    }

    /// The app as shipped (or a UI fixture in Debug when launched with `-fixture <name>`).
    static func make() -> AppModel {
        #if DEBUG
        if let name = UserDefaults.standard.string(forKey: "fixture"), let f = Fixture(rawValue: name) {
            return AppModel.fixture(f)
        }
        #endif
        let web = SystemWebAuthenticator(anchor: { Self.keyWindow() })
        return AppModel(
            account: Account(signIn: AppSignIn(web: web)),
            makeBackend: Self.liveBackend, micPermission: Self.liveMicPermission)
    }

    // MARK: - What the views read

    var trimmedName: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }

    /// The member's name in this show (a signed-in show: the person's name).
    var memberName: String {
        switch target {
        case .guest(_, let name): return name
        case .signedIn: return account.personName
        case nil: return trimmedName
        }
    }

    /// The last join was a guest join (its stop shows on the guest join; a signed-in one's on Your
    /// shows).
    var lastJoinWasGuest: Bool {
        if case .signedIn = target { return false }
        return true
    }

    /// Why the last signed-in join stopped before it was live (Your shows' status, with "Try again"
    /// where it can help); a sign-out shows the sign-in card instead.
    var signedInStop: StatusItem? {
        guard case .signedIn = target, !everLive, joiningShow == nil, case .stopped(let reason) = store.state,
            reason != .signedOut, let text = reason.label
        else { return nil }
        return StatusItem(id: "link", text: text, action: reason.retryLabel)
    }

    /// A show is joining, live or reconnecting.
    var sessionActive: Bool {
        if case .stopped = store.state { return false }
        return true
    }

    var parsedLink: GuestLink? {
        var t = linkText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty else { return nil }
        if !t.contains("://") {
            t = "https://" + t
        }
        guard let url = URL(string: t) else { return nil }
        return LinkPolicy.parse(url, allowAnyHTTPSOrigin: allowAnyHTTPSOrigin)
    }

    var canJoin: Bool { parsedLink != nil && !trimmedName.isEmpty && !sessionActive && !joinPending }

    /// The panel shows while live or reconnecting, and after a stop of a join that reached Live
    /// (the stop shows as a status bar there).
    var showsPanel: Bool {
        guard store.panel != nil else { return false }
        switch store.state {
        case .live, .reconnecting:
            return true
        case .stopped(let reason):
            return everLive && reason != .left && reason != .nameRefused
        default:
            return false
        }
    }

    func micLevel() -> Float {
        backend?.meter() ?? 0
    }

    // MARK: - Actions

    func join() {
        guard let link = parsedLink else {
            linkRefused = true
            return
        }
        linkRefused = false
        join(link, name: trimmedName)
    }

    /// Joins the last show again (Retry, Try again).
    func retry() {
        switch target {
        case .guest(let link, let name): join(link, name: name)
        case .signedIn(let show): joinSignedIn(show: show)
        case nil: break
        }
    }

    /// JOIN on the sign-in card: the guest join with the link (joins at once when the name is known).
    func joinFromSignIn() {
        guard let link = parsedLink else {
            linkRefused = true
            return
        }
        linkRefused = false
        guestForm = true
        if !trimmedName.isEmpty {
            join(link, name: trimmedName)
        }
    }

    /// Back from the guest join to the sign-in card or Your shows.
    func closeGuestForm() {
        guard !sessionActive, !joinPending else { return }
        guestForm = false
        linkRefused = false
    }

    /// Join on Your shows: one tap, the show's panel.
    func joinSignedIn(_ show: MeShow) {
        guard show.joinable else { return }
        joinSignedIn(show: show.id)
    }

    /// "Sign in" on the "Signed out" bar: the sign-in card.
    func signInAgain() {
        if account.stage == .shows { account.sessionEnded() }
        everLive = false
        guestForm = false
    }

    /// Sign out (Your shows, the Settings sheet): a signed-in show is left first.
    func signOut() {
        if case .signedIn = target, sessionActive {
            leave()
        }
        Task { await account.signOut() }
    }

    func leave() {
        backend?.client.leave()
    }

    // MARK: - Probe

    /// A probe can start: live, none running.
    var canProbe: Bool {
        if case .live = store.state { return !probing }
        return false
    }

    /// The probe's talk channel on first open: the first channel the member may talk on.
    func defaultProbeChannel() {
        guard !probeChannelSet else { return }
        probeChannelSet = true
        probeChannel = store.panel?.strips.first(where: \.talkAllowed)?.channel
    }

    func startProbe() {
        guard canProbe, let client = backend?.client else { return }
        probeReport = nil
        client.probeStart(talkChannel: probeChannel)
        probing = true
    }

    /// Leaves probe mode (Stop, Done, the view going away, the show stopping); keeps the report.
    func stopProbe() {
        guard probing else { return }
        probing = false
        if let r = backend?.client.probeStop() {
            probeReport = r
        }
    }

    func input(_ e: PanelInput) {
        backend?.client.input(e: e)
    }

    /// The "Resume" action: reactivate the audio session after an interruption.
    func resumeAudio() {
        backend?.audio.resume()
    }

    /// A universal link (`onOpenURL`, `onContinueUserActivity`) or a pasted link.
    func open(_ url: URL) {
        // `/app/signed-in` completes only the app's own sign-in session (it is not an applink): one
        // that arrives here is ignored, never redeemed and never pasted into the guest link.
        if AppSignIn.isStrayCallback(url) { return }
        guard let link = LinkPolicy.parse(url, allowAnyHTTPSOrigin: allowAnyHTTPSOrigin) else {
            if !sessionActive {
                linkText = url.absoluteString
                linkRefused = true
                guestForm = true
            }
            return
        }
        // A join waiting for the microphone answer keeps its link (the field never shows another).
        guard !joinPending else { return }
        if sessionActive {
            if case .guest(let current, _) = target, current == link { return }
            leavePrompt = LeavePrompt(show: store.panel?.showName ?? "", link: link)
            return
        }
        linkText = Self.text(of: link)
        linkRefused = false
        guestForm = true
        if !trimmedName.isEmpty {
            join(link, name: trimmedName)
        }
    }

    /// "Leave" in the "Leave <show>?" prompt: leave, then join the new link.
    func confirmLeave(_ p: LeavePrompt) {
        leavePrompt = nil
        afterLeave = p.link
        leave()
    }

    func scenePhaseChanged(_ phase: ScenePhase) {
        let active = phase == .active
        foreground = active
        updateTorch()
        backend?.audio.setForeground(active)
        if !active {
            // As the web panel on blur: momentary keys release, latches stay.
            backend?.client.input(e: .releaseMomentary)
        }
    }

    // MARK: -

    private func join(_ link: GuestLink, name: String) {
        guard !name.isEmpty, !sessionActive, !joinPending else { return }
        joinPending = true
        Task { @MainActor in
            let permission = await micPermission()
            guard !sessionActive else {
                joinPending = false
                return
            }
            let b = backend(for: link.origin)
            target = .guest(link, name: name)
            everLive = false
            JoinFlow.joinGuest(
                link, name: name, rejoin: rejoins.get(code: link.code), micPermission: permission,
                ear: ear, sidetoneDb: sidetoneDb, audio: b.audio, client: b.client)
            // joinPending stays set until the client's first state arrives (it hops through the
            // main queue), so a second tap cannot start the join twice.
        }
    }

    private func joinSignedIn(show: String) {
        guard joiningShow == nil, !sessionActive, !joinPending, account.appSession != nil else { return }
        joinPending = true
        joiningShow = show
        account.cancelPendingRefresh()
        Task { @MainActor in
            let permission = await micPermission()
            guard !sessionActive, let session = account.appSession else {
                joinPending = false
                joiningShow = nil
                return
            }
            let b = backend(for: account.origin)
            target = .signedIn(show: show)
            everLive = false
            JoinFlow.joinSignedIn(
                appSession: session, show: show, micPermission: permission,
                ear: ear, sidetoneDb: sidetoneDb, audio: b.audio, client: b.client)
        }
    }

    private func backend(for origin: URL) -> Backend {
        if let b = backend, b.origin == origin {
            return b
        }
        backend?.audio.stop()
        let b = makeBackend(origin, store)
        backend = b
        audioSubscription = b.audio.$status.sink { [weak self] s in self?.audioStatus = s }
        if let kind = network.reported {
            b.client.setNetwork(kind: kind)
        }
        return b
    }

    private func stateChanged(_ s: ClientState) {
        joinPending = false
        switch s {
        case .live:
            everLive = true
            joiningShow = nil
        case .stopped(let reason):
            stopProbe()
            backend?.audio.stop()
            tally = nil
            updateTorch()
            joiningShow = nil
            if reason == .signedOut, case .signedIn = target {
                // The app session is gone (a placement got 401): forget it. The panel shows "Signed
                // out" with "Sign in" when the join had been live; else the sign-in card shows.
                account.sessionEnded(signedOut: true)
            }
            if reason == .left, let next = afterLeave {
                afterLeave = nil
                linkText = Self.text(of: next)
                if !trimmedName.isEmpty {
                    // The state is set after this callback: join on the next turn.
                    DispatchQueue.main.async { [weak self] in
                        guard let self else { return }
                        self.join(next, name: self.trimmedName)
                    }
                }
            }
        default:
            break
        }
    }

    /// Lights the torch on program when switched on, in the foreground, during a show; else off.
    private func updateTorch() {
        let on = TorchPolicy.lit(tally: tally, enabled: torchEnabled && torch.available, foreground: foreground)
        guard on != torchLit else { return }
        torch.flash(on: on)
        torchLit = on
    }

    private func startNetworkMonitor() {
        let m = NWPathMonitor()
        m.pathUpdateHandler = { [weak self] path in
            let sample = PathSample(
                satisfied: path.status == .satisfied,
                wired: path.usesInterfaceType(.wiredEthernet),
                wifi: path.usesInterfaceType(.wifi),
                cellular: path.usesInterfaceType(.cellular),
                interfaces: path.availableInterfaces.map { "\($0.name)#\($0.index)" },
                gateways: path.gateways.map { "\($0)" })
            DispatchQueue.main.async {
                MainActor.assumeIsolated { self?.pathChanged(sample) }
            }
        }
        m.start(queue: DispatchQueue(label: "io.corevideo.connect.path"))
        monitor = m
    }

    private func pathChanged(_ sample: PathSample) {
        network.apply(sample, to: backend?.client)
    }

    private static func text(of link: GuestLink) -> String {
        link.origin.absoluteString + "/j#" + link.code
    }

    // MARK: - Live wiring

    private static func liveBackend(origin: URL, store: PanelStore) -> Backend {
        let client = ConnectClient(origin: origin.absoluteString, listener: store)
        let port = client.audioPort()
        let engine = AudioEngine(port: port)
        let session = AudioSessionController(port: port)
        let audio = AudioSessionCoordinator(client: client, engine: engine, session: session)
        session.coordinator = audio
        return Backend(origin: origin, client: client, audio: audio, meter: { engine.takeInputPeak() })
    }

    /// The window the sign-in sheet presents over.
    private static func keyWindow() -> UIWindow {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        if let w = scenes.flatMap(\.windows).first(where: \.isKeyWindow) ?? scenes.first?.windows.first {
            return w
        }
        return scenes.first.map { UIWindow(windowScene: $0) } ?? UIWindow(frame: .zero)
    }

    private static func liveMicPermission() async -> MicPermission {
        switch AVAudioApplication.shared.recordPermission {
        case .granted:
            return .granted
        case .denied:
            return .denied
        case .undetermined:
            return await AVAudioApplication.requestRecordPermission() ? .granted : .denied
        @unknown default:
            return .denied
        }
    }
}

/// Guest rejoin credentials in the Keychain, one per link code (plan decision 11). The account is a
/// hash of the code, so the code itself is never stored.
struct RejoinStore: Sendable {
    private let keychain = KeychainStore()

    private func account(_ code: String) -> String {
        "guest-rejoin." + SHA256.hash(data: Data(code.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    func get(code: String) -> String? {
        (try? keychain.get(account: account(code))) ?? nil
    }

    func set(code: String, rejoin: String) {
        try? keychain.set(rejoin, account: account(code))
    }
}

extension StopReason {
    /// The status text for a stop ("" never: `.left` has none).
    var label: String? {
        switch self {
        case .left: return nil
        case .signedOut: return "Signed out"
        case .notOnShow: return "Not on this show"
        case .notOpen: return "Not started"
        case .atCapacity: return "Show full"
        case .linkInvalid: return "Link not valid"
        case .nameRefused: return "Name not accepted"
        case .updateRequired: return "Update required"
        case .serverError: return "Server error"
        case .gaveUp: return "No connection"
        case .mediaBlocked: return "Media blocked"
        }
    }

    /// The action a stop offers (joins again), nil when retrying cannot help.
    var retryLabel: String? {
        switch self {
        case .mediaBlocked, .gaveUp: return "Retry"
        case .notOpen, .atCapacity, .serverError: return "Try again"
        default: return nil
        }
    }

    /// The panel's action for a stop: joining again, or "Sign in" when the app session is gone.
    var panelAction: String? {
        self == .signedOut ? "Sign in" : retryLabel
    }
}
