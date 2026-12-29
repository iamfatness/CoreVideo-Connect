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
        XCTAssertEqual(rig.log.entries.first { $0.hasPrefix("mic(") }, "mic(false)")
    }

    func testGrantedWithoutInputIsListenOnly() {
        let rig = Rig()
        rig.session.inputAvailable = false
        JoinFlow.joinGuest(
            link, name: "Grace", rejoin: nil, micPermission: .granted, audio: rig.audio, client: rig.client)
        XCTAssertEqual(rig.log.entries.first { $0.hasPrefix("mic(") }, "mic(false)")
    }

    func testGrantedJoinsWithMicAndRejoin() throws {
        let rig = Rig()
        JoinFlow.joinGuest(
            link, name: "Grace", rejoin: "r1", micPermission: .granted, audio: rig.audio, client: rig.client)
        let mic = try XCTUnwrap(rig.log.index("mic(true)"))
        let join = try XCTUnwrap(rig.log.index("join(abcdefghijklmnopqrstuv,Grace,r1)"))
        XCTAssertLessThan(mic, join)
    }

    /// The Comms ear and the sidetone reach the core before the join (Task 10): the first audio the
    /// member hears is already in the chosen ear.
    func testEarAndSidetoneGoToCoreBeforeJoin() throws {
        let rig = Rig()
        JoinFlow.joinGuest(
            link, name: "Grace", rejoin: nil, micPermission: .granted, ear: .left, sidetoneDb: -18,
            audio: rig.audio, client: rig.client)
        let ear = try XCTUnwrap(rig.log.index("ear(left)"))
        let sidetone = try XCTUnwrap(rig.log.index("sidetone(-18.0)"))
        let join = try XCTUnwrap(rig.log.index("join(abcdefghijklmnopqrstuv,Grace,-)"))
        XCTAssertLessThan(ear, join)
        XCTAssertLessThan(sidetone, join)
    }

    func testDefaultsAreBothEarsAndNoSidetone() throws {
        let rig = Rig()
        JoinFlow.joinGuest(
            link, name: "Grace", rejoin: nil, micPermission: .granted, audio: rig.audio, client: rig.client)
        XCTAssertNotNil(rig.log.index("ear(both)"))
        XCTAssertNotNil(rig.log.index("sidetone(off)"))
    }

    /// A signed-in join (Task 11) keeps the guest join's order: ear, sidetone, mic, audio, then the join.
    func testSignedInJoinKeepsTheOrder() throws {
        let rig = Rig()
        JoinFlow.joinSignedIn(
            appSession: "s1", show: "h1", micPermission: .denied, ear: .right, sidetoneDb: nil,
            audio: rig.audio, client: rig.client)
        let ear = try XCTUnwrap(rig.log.index("ear(right)"))
        let mic = try XCTUnwrap(rig.log.index("mic(false)"))
        let start = try XCTUnwrap(rig.log.index("engine.start(headset)"))
        let join = try XCTUnwrap(rig.log.index("joinSignedIn(s1,h1)"))
        XCTAssertLessThan(ear, mic)
        XCTAssertLessThan(mic, start)
        XCTAssertLessThan(start, join)
        XCTAssertEqual(rig.log.entries.filter { $0.hasPrefix("join(") }, [])
    }
}
