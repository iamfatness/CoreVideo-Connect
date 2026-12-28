import AVFoundation
import ConnectCore
import ConnectKit
import XCTest

@testable import ConnectiPhone

/// The real IO unit on the simulator (plan Task 9): it starts on a real `AudioPort`, the render
/// callback runs, it stops cleanly, and rebuilding between Voice-Processing IO and Remote IO keeps
/// the same port while rendering continues.
@MainActor
final class AudioEngineSmokeTests: XCTestCase {
    private var client: ConnectClient!

    override func setUp() async throws {
        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.playAndRecord, mode: .default, options: AudioRoutePolicy.categoryOptions)
        try session.setPreferredSampleRate(48_000)
        try session.setPreferredIOBufferDuration(0.005)
        try session.setActive(true)
        client = ConnectClient(origin: "https://connect.corevideo.io", listener: PanelStore())
    }

    override func tearDown() async throws {
        client = nil
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    private func run(_ seconds: TimeInterval) {
        RunLoop.current.run(until: Date().addingTimeInterval(seconds))
    }

    func testStartRendersAndStops() throws {
        let engine = AudioEngine(port: client.audioPort())
        try engine.start(for: .headset)
        XCTAssertTrue(engine.isRunning)
        run(1.0)
        XCTAssertGreaterThan(engine.renderCount, 0, "the render callback never ran")
        engine.stop()
        XCTAssertFalse(engine.isRunning)
        XCTAssertEqual(engine.renderCount, 0)
        engine.stop()  // idempotent
    }

    func testRebuildKeepsAudioPort() throws {
        let port = client.audioPort()
        let raw = port.raw()
        let engine = AudioEngine(port: port)

        try engine.start(for: .speaker)
        XCTAssertTrue(engine.voiceProcessing)
        run(0.5)
        XCTAssertGreaterThan(engine.renderCount, 0, "VPIO did not render")

        try engine.rebuild(for: .headset)
        XCTAssertFalse(engine.voiceProcessing)
        XCTAssertEqual(engine.port.raw(), raw)
        run(0.5)
        XCTAssertGreaterThan(engine.renderCount, 0, "Remote IO did not render after the rebuild")

        try engine.rebuild(for: .speaker)
        XCTAssertTrue(engine.voiceProcessing)
        XCTAssertEqual(engine.port.raw(), raw)
        XCTAssertEqual(client.audioPort().raw(), raw, "the client's port is the same object for its life")
        run(0.5)
        XCTAssertGreaterThan(engine.renderCount, 0, "VPIO did not render after the second rebuild")

        engine.stop()
    }
}

/// Voice-Processing IO refusing a format (Task 9 review I2): the speaker route still gets audio.
/// The unit calls are the real ones except the refused format.
@MainActor
final class AudioEngineFallbackTests: XCTestCase {
    private var client: ConnectClient!

    override func setUp() async throws {
        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.playAndRecord, mode: .voiceChat, options: AudioRoutePolicy.categoryOptions)
        try session.setActive(true)
        client = ConnectClient(origin: "https://connect.corevideo.io", listener: PanelStore())
    }

    override func tearDown() async throws {
        client = nil
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    /// Refuses the output bus format when `refuse(voiceProcessing, channels)` says so.
    private func calls(refuse: @escaping (Bool, UInt32) -> Bool) -> AudioEngine.UnitCalls {
        var c = AudioEngine.UnitCalls.system
        let real = c.setStreamFormat
        c.setStreamFormat = { unit, vp, scope, element, format in
            if scope == kAudioUnitScope_Input, element == 0, refuse(vp, format.pointee.mChannelsPerFrame) {
                return OSStatus(kAudioUnitErr_FormatNotSupported)
            }
            return real(unit, vp, scope, element, format)
        }
        return c
    }

    private func run(_ seconds: TimeInterval) {
        RunLoop.current.run(until: Date().addingTimeInterval(seconds))
    }

    func testVPIOStereoRefusedFallsBackToVPIOMono() throws {
        let port = client.audioPort()
        let engine = AudioEngine(port: port, calls: calls { vp, ch in vp && ch == 2 })
        try engine.start(for: .speaker)
        XCTAssertEqual(engine.mode, .voiceProcessingMono)
        XCTAssertTrue(engine.voiceProcessing)
        run(0.5)
        XCTAssertGreaterThan(engine.renderCount, 0, "VPIO mono did not render")
        XCTAssertEqual(engine.port.raw(), port.raw())
        engine.stop()
        XCTAssertNil(engine.mode)
    }

    func testVPIORefusedFallsBackToRemoteIO() throws {
        let engine = AudioEngine(port: client.audioPort(), calls: calls { vp, _ in vp })
        try engine.start(for: .speaker)
        XCTAssertEqual(engine.mode, .remoteIO)
        XCTAssertFalse(engine.voiceProcessing)
        run(0.5)
        XCTAssertGreaterThan(engine.renderCount, 0, "the Remote IO fallback did not render")
        engine.stop()
    }

    func testHeadsetRouteNeverUsesVPIO() throws {
        let engine = AudioEngine(port: client.audioPort(), calls: calls { vp, _ in vp })
        try engine.start(for: .headset)
        XCTAssertEqual(engine.mode, .remoteIO)
        engine.stop()
    }

    func testEverythingRefusedThrows() {
        let engine = AudioEngine(port: client.audioPort(), calls: calls { _, _ in true })
        XCTAssertThrowsError(try engine.start(for: .speaker))
        XCTAssertFalse(engine.isRunning)
        XCTAssertNil(engine.mode)
    }
}

/// The Keychain round trip in the app's test host (Task 7 carry-over: an unsigned `swift test` on
/// macOS cannot reach the data protection keychain). CI builds with CODE_SIGNING_ALLOWED=NO; if the
/// simulator still refuses (no keychain entitlement without a signature) the test says so as a skip.
final class KeychainHostTests: XCTestCase {
    func testRoundTripInAppHost() throws {
        let store = KeychainStore()
        let account = "host-test-\(UUID().uuidString)"
        do {
            try store.set("first", account: account)
        } catch KeychainStore.Failure.status(errSecMissingEntitlement) {
            throw XCTSkip("keychain refused the unsigned simulator host (errSecMissingEntitlement)")
        }
        defer { try? store.delete(account: account) }
        XCTAssertEqual(try store.get(account: account), "first")
        try store.set("second", account: account)
        XCTAssertEqual(try store.get(account: account), "second")
        try store.delete(account: account)
        XCTAssertNil(try store.get(account: account))
    }

    func testRejoinStoreRoundTrip() throws {
        let probe = KeychainStore()
        do {
            try probe.set("x", account: "host-probe")
            try probe.delete(account: "host-probe")
        } catch KeychainStore.Failure.status(errSecMissingEntitlement) {
            throw XCTSkip("keychain refused the unsigned simulator host (errSecMissingEntitlement)")
        }
        let code = "code-\(UUID().uuidString)"
        let store = RejoinStore()
        XCTAssertNil(store.get(code: code))
        store.set(code: code, rejoin: "r1")
        XCTAssertEqual(store.get(code: code), "r1")
        // The account is a hash of the code: the code itself is not stored.
        XCTAssertNil(try probe.get(account: "guest-rejoin." + code))
    }
}
