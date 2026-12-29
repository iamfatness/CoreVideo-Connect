import AVFoundation
import Combine
import ConnectCore
import ConnectKit
import CryptoKit
import Foundation
import Network
import SwiftUI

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

/// The app: one panel store, the backend, the guest link and name, universal links, the network
/// path, the scene phase.
@MainActor
final class AppModel: ObservableObject {
    struct LeavePrompt: Identifiable {
        let id = UUID()
        let show: String
        let link: GuestLink
    }

    let store = PanelStore()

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
    /// The panel's identity: bumped only by the Debug fixture `-fixture-rebuild-on-press` to rebuild
    /// the layout mid-hold, as a rotation or a Split View resize does (always 0 in a show).
    @Published var layoutGeneration = 0
    let torch: TorchControl

    /// The mic meter reads the IO thread's peak (false in UI fixtures: a fixed level, so the UI
    /// stays idle for XCUITest).
    let liveMeter: Bool

    private(set) var backend: Backend?
    private var target: (link: GuestLink, name: String)?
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
        makeBackend: @escaping @MainActor (URL, PanelStore) -> Backend,
        micPermission: @escaping @MainActor () async -> MicPermission,
        liveMeter: Bool = true,
        monitorNetwork: Bool = true,
        defaults: UserDefaults = .standard,
        torch: TorchControl? = nil
    ) {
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
        return AppModel(makeBackend: Self.liveBackend, micPermission: Self.liveMicPermission)
    }

    // MARK: - What the views read

    var trimmedName: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }

    /// The member's name in this show.
    var memberName: String { target?.name ?? trimmedName }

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
        guard let t = target else { return }
        join(t.link, name: t.name)
    }

    func leave() {
        backend?.client.leave()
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
        guard let link = LinkPolicy.parse(url, allowAnyHTTPSOrigin: allowAnyHTTPSOrigin) else {
            if !sessionActive {
                linkText = url.absoluteString
                linkRefused = true
            }
            return
        }
        // A join waiting for the microphone answer keeps its link (the field never shows another).
        guard !joinPending else { return }
        if sessionActive {
            guard link != target?.link else { return }
            leavePrompt = LeavePrompt(show: store.panel?.showName ?? "", link: link)
            return
        }
        linkText = Self.text(of: link)
        linkRefused = false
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
            target = (link, name)
            everLive = false
            JoinFlow.joinGuest(
                link, name: name, rejoin: rejoins.get(code: link.code), micPermission: permission,
                ear: ear, sidetoneDb: sidetoneDb, audio: b.audio, client: b.client)
            // joinPending stays set until the client's first state arrives (it hops through the
            // main queue), so a second tap cannot start the join twice.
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
        case .stopped(let reason):
            backend?.audio.stop()
            tally = nil
            updateTorch()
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
}
