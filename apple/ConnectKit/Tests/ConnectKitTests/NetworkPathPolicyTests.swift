import ConnectCore
import XCTest

@testable import ConnectKit

final class NetworkPathPolicyTests: XCTestCase {
    func testKinds() {
        XCTAssertEqual(PathSample(satisfied: true, wired: true, wifi: true).kind, .wired)
        XCTAssertEqual(PathSample(satisfied: true, wifi: true, cellular: true).kind, .wiFi)
        XCTAssertEqual(PathSample(satisfied: true, cellular: true).kind, .cellular)
        XCTAssertEqual(PathSample(satisfied: true).kind, .other)
        XCTAssertNil(PathSample(satisfied: false, wifi: true).kind)
    }

    /// `set_network` only on a change of interface type (Task 6 review carry-over).
    func testReportsOnlyInterfaceTypeChanges() {
        var p = NetworkPathPolicy()
        XCTAssertEqual(p.update(PathSample(satisfied: true, wifi: true)), .wiFi)
        XCTAssertNil(p.update(PathSample(satisfied: true, wifi: true)), "same Wi-Fi again")
        XCTAssertNil(p.update(PathSample(satisfied: false, wifi: true)), "no connectivity is not a kind")
        XCTAssertNil(p.update(PathSample(satisfied: true, wifi: true)), "back on the same type")
        XCTAssertEqual(p.update(PathSample(satisfied: true, cellular: true)), .cellular)
        XCTAssertEqual(p.update(PathSample(satisfied: true, wifi: true)), .wiFi)
        XCTAssertEqual(p.update(PathSample(satisfied: true, wired: true, wifi: true)), .wired)
        XCTAssertEqual(p.reported, .wired)
    }
}
