import ConnectCore
import Foundation
import XCTest

@testable import ConnectKit

final class CommsPrefsTests: XCTestCase {
    private var defaults: UserDefaults!
    private let suite = "io.corevideo.connect.tests.commsprefs"

    override func setUp() {
        UserDefaults().removePersistentDomain(forName: suite)
        defaults = UserDefaults(suiteName: suite)
    }

    override func tearDown() {
        UserDefaults().removePersistentDomain(forName: suite)
    }

    /// `connect.ear` holds the web's values (`both|left|right`); absent or unknown is Both.
    func testEarDefaultsToBothAndUsesTheWebValues() {
        XCTAssertEqual(CommsPrefs.ear(defaults), .both)
        defaults.set("left", forKey: "connect.ear")
        XCTAssertEqual(CommsPrefs.ear(defaults), .left)
        defaults.set("right", forKey: "connect.ear")
        XCTAssertEqual(CommsPrefs.ear(defaults), .right)
        defaults.set("Left", forKey: "connect.ear")
        XCTAssertEqual(CommsPrefs.ear(defaults), .both)
        CommsPrefs.setEar(.left, defaults)
        XCTAssertEqual(defaults.string(forKey: "connect.ear"), "left")
        CommsPrefs.setEar(.both, defaults)
        XCTAssertEqual(defaults.string(forKey: "connect.ear"), "both")
    }

    /// `connect.sidetone` is a level in dB; absent is off.
    func testSidetoneAbsentIsOffAndLevelsAreClamped() {
        XCTAssertNil(CommsPrefs.sidetoneDb(defaults))
        CommsPrefs.setSidetoneDb(-18, defaults)
        XCTAssertEqual(CommsPrefs.sidetoneDb(defaults), -18)
        CommsPrefs.setSidetoneDb(6, defaults)
        XCTAssertEqual(CommsPrefs.sidetoneDb(defaults), 0)
        CommsPrefs.setSidetoneDb(-90, defaults)
        XCTAssertEqual(CommsPrefs.sidetoneDb(defaults), CommsPrefs.sidetoneRange.lowerBound)
        CommsPrefs.setSidetoneDb(.nan, defaults)
        XCTAssertNil(CommsPrefs.sidetoneDb(defaults))
        CommsPrefs.setSidetoneDb(-12, defaults)
        CommsPrefs.setSidetoneDb(nil, defaults)
        XCTAssertNil(defaults.object(forKey: "connect.sidetone"))
        defaults.set("loud", forKey: "connect.sidetone")
        XCTAssertNil(CommsPrefs.sidetoneDb(defaults))
    }

    func testTorchIsOffByDefault() {
        XCTAssertFalse(CommsPrefs.torch(defaults))
        CommsPrefs.setTorch(true, defaults)
        XCTAssertTrue(CommsPrefs.torch(defaults))
        XCTAssertTrue(defaults.bool(forKey: "connect.torch"))
    }

    /// The torch is lit only on program, only when enabled and only in the foreground; never on
    /// preview, clear, no signal or unbound.
    func testTorchOnlyOnProgramWhenEnabledInTheForeground() {
        XCTAssertTrue(TorchPolicy.lit(tally: .program, enabled: true, foreground: true))
        XCTAssertFalse(TorchPolicy.lit(tally: .program, enabled: false, foreground: true))
        XCTAssertFalse(TorchPolicy.lit(tally: .program, enabled: true, foreground: false))
        for t: Tally? in [.preview, .clear, .noSignal, nil] {
            XCTAssertFalse(TorchPolicy.lit(tally: t, enabled: true, foreground: true), "\(String(describing: t))")
        }
    }
}
