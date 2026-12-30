import UIKit
import XCTest

/// The latency probe (Task 12) on the `panel-pro` fixture: Settings -> Probe (full screen), the talk channel,
/// Start/Stop, the report's numbers and Share JSON. The preview client latches the probe's channel
/// as the core does and returns a fixed report on Stop (`-fixture-probe-report YES` shows it at
/// once, for the audit).
final class ProbeUITests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    override func tearDown() {
        XCUIDevice.shared.orientation = .portrait
    }

    private func launch(_ theme: String = "dark", extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-fixture", "panel-pro", "-theme", theme] + extra
        app.launch()
        XCTAssertTrue(app.buttons["Talk Production"].waitForExistence(timeout: 15), "panel did not show")
        return app
    }

    private func any(_ app: XCUIApplication, _ id: String) -> XCUIElement {
        app.descendants(matching: .any)[id]
    }

    /// Settings, then Probe (scrolled to at large text sizes).
    private func openProbe(_ app: XCUIApplication) {
        app.buttons["Settings"].tap()
        let probe = app.buttons["probe"]
        XCTAssertTrue(probe.waitForExistence(timeout: 5))
        var n = 0
        while !probe.isHittable && n < 4 {
            app.swipeUp()
            n += 1
        }
        probe.tap()
        XCTAssertTrue(app.buttons["probe-start"].waitForExistence(timeout: 5), "Probe did not open")
    }

    /// The label, in any case (the action buttons' text is upper-cased).
    private func waitLabel(_ e: XCUIElement, _ label: String, timeout: TimeInterval = 5) -> Bool {
        let p = NSPredicate(format: "label ==[c] %@", label)
        return XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: p, object: e)], timeout: timeout) == .completed
    }

    /// Behaviour, not layout: one orientation (the audit covers both on an iPad).
    func testProbeRunsReportsAndNeverOutlivesItsView() {
        let app = launch()
        let talk = app.buttons["Talk Production"]
        openProbe(app)
        XCTAssertTrue(waitFor(app.buttons["probe-channel-1"], selected: true), "the first talk channel is the default")
        XCTAssertFalse(app.buttons["probe-channel-4"].exists, "a listen-only channel is offered")
        XCTAssertFalse(any(app, "probe-emitted").exists, "numbers before a run")

        let start = app.buttons["probe-start"]
        start.tap()
        XCTAssertTrue(waitLabel(start, "Stop"))
        XCTAssertFalse(app.buttons["probe-channel-2"].isEnabled, "the channel changed during a run")
        start.tap()
        XCTAssertTrue(waitLabel(start, "Start"))
        let emitted = any(app, "probe-emitted")
        XCTAssertTrue(emitted.waitForExistence(timeout: 5))
        XCTAssertEqual(text(emitted), "150")
        XCTAssertEqual(text(any(app, "probe-heard")), "148")
        XCTAssertEqual(text(any(app, "probe-path")), "direct")
        XCTAssertTrue(any(app, "probe-share").exists)

        // Running again, then Done without Stop: probe mode ends with the view, its latch with it.
        start.tap()
        XCTAssertTrue(waitLabel(start, "Stop"))
        app.buttons["probe-done"].tap()
        XCTAssertTrue(waitGone(start))
        app.buttons["probe"].swipeDown(velocity: .fast)
        XCTAssertTrue(talk.waitForExistence(timeout: 5))
        XCTAssertTrue(waitNot(talk, value: "Latched"), "the probe latch outlived probe mode")
        RunLoop.current.run(until: Date().addingTimeInterval(1))
        XCTAssertNotEqual(text(talk), "Latched")
        app.terminate()
    }

    /// The Probe screen with a report, dark and light, default and XL text, every orientation.
    func testAccessibilityAuditProbe() {
        continueAfterFailure = true
        let sizes: [(String, [String])] = [
            ("default", []),
            ("XL", ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryXL"]),
        ]
        for o in orientations {
            XCUIDevice.shared.orientation = o
            for theme in ["dark", "light"] {
                for (size, args) in sizes {
                    let app = launch(theme, extra: ["-fixture-probe-report", "YES"] + args)
                    openProbe(app)
                    XCTAssertTrue(any(app, "probe-emitted").waitForExistence(timeout: 5))
                    let issues = audit(app)
                    if !issues.isEmpty {
                        print(app.debugDescription)
                    }
                    XCTAssertTrue(
                        issues.isEmpty,
                        "audit probe \(theme) \(size) \(o.rawValue):\n" + issues.joined(separator: "\n"))
                    app.terminate()
                }
            }
        }
    }
}
