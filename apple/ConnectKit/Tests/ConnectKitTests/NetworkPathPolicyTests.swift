import ConnectCore
import XCTest

@testable import ConnectKit

/// A fake `NWPathMonitor`: path samples in, the calls the client saw out.
@MainActor
final class NetworkPathPolicyTests: XCTestCase {
    private func wifi(_ iface: String = "en0#1", gw: String = "192.168.1.1") -> PathSample {
        PathSample(satisfied: true, wifi: true, interfaces: [iface], gateways: [gw])
    }

    private let cell = PathSample(satisfied: true, cellular: true, interfaces: ["pdp_ip0#3"], gateways: ["10.0.0.1"])
    private let down = PathSample(satisfied: false)

    private func run(_ samples: [PathSample]) -> [String] {
        let log = CallLog()
        let client = FakeClient(log: log)
        var policy = NetworkPathPolicy()
        for s in samples {
            policy.apply(s, to: client)
        }
        return log.entries
    }

    func testKinds() {
        XCTAssertEqual(PathSample(satisfied: true, wired: true, wifi: true).kind, .wired)
        XCTAssertEqual(PathSample(satisfied: true, wifi: true, cellular: true).kind, .wiFi)
        XCTAssertEqual(PathSample(satisfied: true, cellular: true).kind, .cellular)
        XCTAssertEqual(PathSample(satisfied: true).kind, .other)
        XCTAssertNil(PathSample(satisfied: false, wifi: true).kind)
    }

    /// `set_network` only on a change of interface type (Task 6 review carry-over); repeats are
    /// nothing.
    func testSetNetworkOnlyOnTypeChange() {
        XCTAssertEqual(
            run([wifi(), wifi(), wifi(), cell, cell, wifi()]),
            ["network(wiFi)", "network(cellular)", "network(wiFi)"])
    }

    /// Wi-Fi off and on again with no other path (Wi-Fi-only iPad, Control Center toggle): one
    /// `network_changed` when connectivity returns on the same type.
    func testGapOnSameTypeIsANetworkChange() {
        XCTAssertEqual(run([wifi(), down, down, wifi()]), ["network(wiFi)", "networkChanged"])
    }

    /// Wi-Fi network A to Wi-Fi network B (another interface index or gateway): `network_changed`.
    func testOtherWiFiNetworkIsANetworkChange() {
        XCTAssertEqual(
            run([wifi(), wifi(gw: "10.1.1.1"), wifi(gw: "10.1.1.1"), wifi("en0#2", gw: "10.1.1.1")]),
            ["network(wiFi)", "networkChanged", "networkChanged"])
    }

    /// A secondary interface (cellular data, VPN, Wi-Fi Calling) appearing or disappearing, or the
    /// same gateways in another order, leaves the primary path alone: nothing.
    func testSecondaryInterfaceAndGatewayOrderAreNothing() {
        let a = PathSample(satisfied: true, wifi: true, interfaces: ["en0#1"], gateways: ["10.0.0.1", "fe80::1"])
        let withCell = PathSample(
            satisfied: true, wifi: true, interfaces: ["en0#1", "pdp_ip0#3"], gateways: ["10.0.0.1", "fe80::1"])
        let withVPN = PathSample(
            satisfied: true, wifi: true, interfaces: ["en0#1", "utun4#9", "pdp_ip0#3"], gateways: ["10.0.0.1", "fe80::1"])
        let reordered = PathSample(satisfied: true, wifi: true, interfaces: ["en0#1"], gateways: ["fe80::1", "10.0.0.1"])
        XCTAssertEqual(run([a, withCell, withVPN, a, reordered, withCell]), ["network(wiFi)"])
    }

    /// The primary path's gateway set changing is a network change.
    func testPrimaryGatewayChangeIsANetworkChange() {
        let a = PathSample(satisfied: true, wifi: true, interfaces: ["en0#1"], gateways: ["10.0.0.1", "fe80::1"])
        let b = PathSample(satisfied: true, wifi: true, interfaces: ["en0#1"], gateways: ["10.0.0.254", "fe80::1"])
        XCTAssertEqual(run([a, b]), ["network(wiFi)", "networkChanged"])
    }

    func testNoConnectivityBeforeTheFirstPathIsNothing() {
        XCTAssertEqual(run([down, wifi()]), ["network(wiFi)"])
    }

    func testUpdateResults() {
        var p = NetworkPathPolicy()
        XCTAssertEqual(p.update(wifi()), .kind(.wiFi))
        XCTAssertNil(p.update(wifi()))
        XCTAssertNil(p.update(down))
        XCTAssertEqual(p.update(wifi()), .changed)
        XCTAssertEqual(p.update(cell), .kind(.cellular))
        XCTAssertEqual(p.reported, .cellular)
    }
}
