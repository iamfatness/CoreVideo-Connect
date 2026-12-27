import ConnectCore
import XCTest

@testable import ConnectKit

@MainActor
final class JoinFlowTests: XCTestCase {
    private let link = GuestLink(origin: LinkPolicy.productionOrigin, code: "abcdefghijklmnopqrstuv")

    /// Review Focus 1: permission denied -> `set_mic(false)` before the join; the unit still runs
    /// (the member hears).
    func testMicDeniedJoinsListenOnly() throws {
        let rig = Rig()
        JoinFlow.joinGuest(
            link, name: "Grace", rejoin: nil, micPermission: .denied, audio: rig.audio, client: rig.client)
        let mic = try XCTUnwrap(rig.log.index("mic(false)"))
        let join = try XCTUnwrap(rig.log.index("join(abcdefghijklmnopqrstuv,Grace,-)"))
        XCTAssertLessThan(mic, join)
        XCTAssertEqual(rig.log.count("mic(true)"), 0)
        XCTAssertEqual(rig.log.count("engine.start(headset)"), 1)
        XCTAssertEqual(rig.audio.status, .running)
    }

    func testUndeterminedPermissionIsListenOnly() {
        let rig = Rig()
        JoinFlow.joinGuest(
            link, name: "Grace", rejoin: nil, micPermission: .undetermined, audio: rig.audio, client: rig.client)
        XCTAssertEqual(rig.log.entries.first, "mic(false)")
    }

    func testGrantedWithoutInputIsListenOnly() {
        let rig = Rig()
        rig.session.inputAvailable = false
        JoinFlow.joinGuest(
            link, name: "Grace", rejoin: nil, micPermission: .granted, audio: rig.audio, client: rig.client)
        XCTAssertEqual(rig.log.entries.first, "mic(false)")
    }

    func testGrantedJoinsWithMicAndRejoin() throws {
        let rig = Rig()
        JoinFlow.joinGuest(
            link, name: "Grace", rejoin: "r1", micPermission: .granted, audio: rig.audio, client: rig.client)
        let mic = try XCTUnwrap(rig.log.index("mic(true)"))
        let join = try XCTUnwrap(rig.log.index("join(abcdefghijklmnopqrstuv,Grace,r1)"))
        XCTAssertLessThan(mic, join)
    }
}
