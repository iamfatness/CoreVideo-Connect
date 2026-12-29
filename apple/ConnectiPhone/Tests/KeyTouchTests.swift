import ConnectCore
import XCTest

@testable import ConnectiPhone

/// The key touch state machine (`KeyTouch`): one press per touch, then exactly one release (a lift)
/// or one cancel (the system cancelled the touch, or the key's view went away). A cancel is never a
/// release, so the core never reads it as a tap and latches.
final class KeyTouchTests: XCTestCase {
    func testLiftReleases() {
        var t = KeyTouch()
        XCTAssertEqual(t.began(), .press)
        XCTAssertNil(t.began(), "a moving touch presses once")
        XCTAssertEqual(t.lifted(), .release)
        XCTAssertNil(t.cancelled(), "the gesture state's reset after a lift sends nothing")
        XCTAssertFalse(t.down)
    }

    /// A touch the system cancels within the 260 ms tap window: a cancel, never a release.
    func testCancelledTouchIsACancelNeverARelease() {
        var t = KeyTouch()
        XCTAssertEqual(t.began(), .press)
        XCTAssertEqual(t.cancelled(), .cancel)
        XCTAssertNil(t.lifted(), "a late lift after the cancel sends nothing")
        XCTAssertNil(t.cancelled())
    }

    /// The view goes away mid-hold (`onDisappear`), then the gesture state resets: one cancel.
    func testDisappearThenResetCancelsOnce() {
        var t = KeyTouch()
        _ = t.began()
        XCTAssertEqual(t.cancelled(), .cancel)
        XCTAssertNil(t.cancelled())
    }

    /// A double tap: the first touch's late cancel (the gesture state's reset, a run-loop turn
    /// later) arrives while the second touch is down and must not cancel it.
    func testALateCancelForAnEarlierTouchDoesNothing() {
        var t = KeyTouch()
        XCTAssertEqual(t.began(), .press)
        let first = t.touch
        XCTAssertEqual(t.lifted(), .release)
        XCTAssertEqual(t.began(), .press)
        XCTAssertNil(t.cancelled(touch: first))
        XCTAssertTrue(t.down)
        XCTAssertEqual(t.lifted(), .release)
    }

    func testNothingWithoutATouch() {
        var t = KeyTouch()
        XCTAssertNil(t.lifted())
        XCTAssertNil(t.cancelled())
        XCTAssertEqual(t.began(), .press)
    }

    // All talk's double tap (`AllTalkTaps`), on a stand-in for the core's All talk key: a press keys
    // it (or unlatches it), a release lets a held key go, a latch latches.

    private func run(_ inputs: [PanelInput], _ key: inout KeyState) {
        for e in inputs {
            switch e {
            case .allPress: key = key == .latched ? .off : .held
            case .allRelease: if key == .held { key = .off }
            case .allLatch: key = key == .latched ? .off : .latched
            default: XCTFail("All talk sent \(e)")
            }
        }
    }

    private func latches(_ inputs: [PanelInput]) -> Bool {
        inputs.contains { if case .allLatch = $0 { return true } else { return false } }
    }

    private let t0 = Date(timeIntervalSinceReferenceDate: 1000)
    private let gap: TimeInterval = 0.35

    private func at(_ s: TimeInterval) -> Date { t0.addingTimeInterval(s) }

    /// The second press of a double tap is cancelled (a system alert, a rebuild) 0.05 s in: All
    /// talk is released, never latched, and the cancel is not a tap (a quick tap after it is a
    /// first tap again).
    func testAllTalkCancelledShortSecondPressNeverLatches() {
        var taps = AllTalkTaps()
        var key = KeyState.off
        run(taps.pressed(at: at(0), latched: false, gap: gap), &key)
        run(taps.lifted(at: at(0.1)), &key)
        XCTAssertEqual(key, .off, "a tap keyed All talk")
        run(taps.pressed(at: at(0.2), latched: key == .latched, gap: gap), &key)
        XCTAssertEqual(key, .held)
        let cancel = taps.cancelled()
        XCTAssertFalse(latches(cancel), "a cancelled second press latched All talk")
        run(cancel, &key)
        XCTAssertEqual(key, .off, "a cancelled second press left All talk on")
        run(taps.pressed(at: at(0.3), latched: key == .latched, gap: gap), &key)
        let lift = taps.lifted(at: at(0.35))
        XCTAssertFalse(latches(lift), "a cancel counted toward a double tap")
        run(lift, &key)
        XCTAssertEqual(key, .off)
    }

    /// A cancelled first press is not a tap: a quick tap after it does not latch.
    func testAllTalkCancelledFirstPressIsNotATap() {
        var taps = AllTalkTaps()
        var key = KeyState.off
        run(taps.pressed(at: at(0), latched: false, gap: gap), &key)
        run(taps.cancelled(), &key)
        run(taps.pressed(at: at(0.1), latched: key == .latched, gap: gap), &key)
        let lift = taps.lifted(at: at(0.2))
        XCTAssertFalse(latches(lift))
        run(lift, &key)
        XCTAssertEqual(key, .off)
    }

    /// Two taps inside the gap latch at the second lift; a tap then unlatches.
    func testAllTalkDoubleTapLatchesAtTheSecondLift() {
        var taps = AllTalkTaps()
        var key = KeyState.off
        run(taps.pressed(at: at(0), latched: false, gap: gap), &key)
        run(taps.lifted(at: at(0.1)), &key)
        run(taps.pressed(at: at(0.3), latched: key == .latched, gap: gap), &key)
        let lift = taps.lifted(at: at(0.4))
        XCTAssertTrue(latches(lift))
        run(lift, &key)
        XCTAssertEqual(key, .latched)
        run(taps.pressed(at: at(1.0), latched: key == .latched, gap: gap), &key)
        run(taps.lifted(at: at(1.1)), &key)
        XCTAssertEqual(key, .off, "a tap did not unlatch")
    }

    /// A tap and then a hold inside the gap stays momentary: off at the lift.
    func testAllTalkTapThenHoldReleasesOnLift() {
        var taps = AllTalkTaps()
        var key = KeyState.off
        run(taps.pressed(at: at(0), latched: false, gap: gap), &key)
        run(taps.lifted(at: at(0.1)), &key)
        run(taps.pressed(at: at(0.3), latched: key == .latched, gap: gap), &key)
        let lift = taps.lifted(at: at(1.3))
        XCTAssertFalse(latches(lift))
        run(lift, &key)
        XCTAssertEqual(key, .off)
    }
}
