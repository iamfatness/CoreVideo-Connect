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
}
