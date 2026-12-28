import UIKit
import XCTest

/// The panel on UI fixtures (Debug `-fixture <name>`: a scripted panel, no network, no audio).
/// On an iPad every check runs in landscape and in portrait.
final class PanelUITests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    override func tearDown() {
        XCUIDevice.shared.orientation = .portrait
    }

    private var isPad: Bool { UIDevice.current.userInterfaceIdiom == .pad }

    /// The orientations to check on this device: portrait on an iPhone; both on an iPad.
    private var orientations: [UIDeviceOrientation] { isPad ? [.landscapeLeft, .portrait] : [.portrait] }

    private func launch(_ fixture: String, theme: String = "dark", extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-fixture", fixture, "-theme", theme] + extra
        app.launch()
        XCTAssertTrue(app.buttons["Talk Production"].waitForExistence(timeout: 15), "panel did not show")
        return app
    }

    func testStripsMatchFixture() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch("panel-busy")
            XCTAssertTrue(app.staticTexts["Late Night Live"].exists)
            for name in ["Production", "Camera", "Audio", "Director"] {
                XCTAssertTrue(app.buttons["Talk \(name)"].exists, "Talk \(name) (\(o.rawValue))")
                XCTAssertTrue(app.buttons["Talk \(name)"].isEnabled)
            }
            // Strip 4 is listen-only: no talk key.
            XCTAssertFalse(app.buttons["Talk Stage"].exists)
            let talker = NSPredicate(format: "label CONTAINS 'Maya Okafor' OR value CONTAINS 'Maya Okafor'")
            XCTAssertTrue(app.descendants(matching: .any).matching(talker).firstMatch.exists, "talker on strip 1")
            XCTAssertTrue(app.descendants(matching: .any)["strip-5"].exists)

            // A tap latches; a press on the latched key unlatches.
            let talk = app.buttons["Talk Camera"]
            talk.tap()
            XCTAssertTrue(waitFor(talk, value: "Latched"), "tap did not latch (\(o.rawValue))")
            talk.tap()
            XCTAssertTrue(waitNot(talk, value: "Latched"), "press did not unlatch (\(o.rawValue))")
            // Press and hold talks while held.
            talk.press(forDuration: 1.0)
            XCTAssertTrue(waitNot(talk, value: "Latched"), "hold latched (\(o.rawValue))")
            app.terminate()
        }
    }

    func testAccessibilityAudit() throws {
        // Every fixture, theme and orientation reports, not only the first that fails.
        continueAfterFailure = true
        for o in orientations {
            XCUIDevice.shared.orientation = o
            for fixture in ["panel-busy", "panel-idle", "panel-talking", "audio-interrupted"] {
                for theme in ["dark", "light"] {
                    let app = launch(fixture, theme: theme)
                    // Every issue is collected with the element it names and fails the test below
                    // (the handler only takes over the reporting, so the log says what to fix).
                    let issues = audit(app)
                    if !issues.isEmpty {
                        // The tree, for issues the audit reports without an element.
                        print(app.debugDescription)
                    }
                    XCTAssertTrue(
                        issues.isEmpty,
                        "audit \(fixture) \(theme) \(o.rawValue):\n" + issues.joined(separator: "\n"))
                    app.terminate()
                }
            }
        }
    }

    /// Review Focus 1: listen-only (permission denied): talk keys disabled, still listening.
    func testMicDeniedShowsListenOnly() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch("panel-nomic")
            XCTAssertTrue(app.descendants(matching: .any)["mic"].label == "Listen only")
            for name in ["Production", "Camera", "Audio", "Director"] {
                XCTAssertFalse(app.buttons["Talk \(name)"].isEnabled, "Talk \(name) enabled without a mic")
            }
            app.terminate()
        }
    }

    func testUniversalLinkWhileLiveAsksBeforeLeaving() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch(
                "panel-busy",
                extra: ["-fixture-open-link", "https://connect.corevideo.io/j#anotherlinkanotherlink00"])
            let alert = app.alerts["Leave Late Night Live?"]
            XCTAssertTrue(alert.waitForExistence(timeout: 10), "no Leave prompt (\(o.rawValue))")
            XCTAssertTrue(alert.buttons["Leave"].exists)
            alert.buttons["Cancel"].tap()
            XCTAssertTrue(waitGone(alert))
            XCTAssertTrue(app.buttons["Talk Production"].exists, "Cancel left the show")
            XCTAssertTrue(app.staticTexts["Late Night Live"].exists)
            app.terminate()
        }
    }

    /// "Leave" in the prompt leaves and joins the new link.
    func testUniversalLinkWhileLiveLeaveJoinsTheNewLink() {
        let app = launch(
            "panel-busy", extra: ["-fixture-open-link", "https://connect.corevideo.io/j#anotherlinkanotherlink00"])
        let alert = app.alerts["Leave Late Night Live?"]
        XCTAssertTrue(alert.waitForExistence(timeout: 10), "no Leave prompt")
        alert.buttons["Leave"].tap()
        XCTAssertTrue(app.staticTexts["Second Show"].waitForExistence(timeout: 10), "the new link was not joined")
        app.terminate()
    }

    /// An interruption iOS never ended (activation refused): "Audio interrupted" always offers
    /// Resume, and Resume brings the audio back.
    func testAudioInterruptedOffersResume() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch("audio-interrupted")
            XCTAssertTrue(app.staticTexts["Audio interrupted"].waitForExistence(timeout: 10), "(\(o.rawValue))")
            let resume = app.buttons["Resume"]
            XCTAssertTrue(resume.exists)
            resume.tap()
            XCTAssertTrue(waitGone(app.staticTexts["Audio interrupted"]), "Resume did not clear it")
            app.terminate()
        }
    }

    func testMediaBlockedState() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch("media-blocked")
            XCTAssertTrue(app.staticTexts["Media blocked"].waitForExistence(timeout: 10), "(\(o.rawValue))")
            XCTAssertTrue(app.buttons["Retry"].exists)
            app.terminate()
        }
    }

    /// Runs the audit and returns every issue with the element it names (the handler only takes
    /// over the reporting; any issue fails the caller). An audit that did not finish in time
    /// (XCTest error -56: the first audit on a cold simulator, seen on the iPad and on the iPhone) is
    /// run again, up to three attempts; one that still does not finish is itself an issue.
    private func audit(_ app: XCUIApplication) -> [String] {
        // Let the launch settle (first frames, the fixture's join) before the audit walks the tree.
        _ = app.wait(for: .runningForeground, timeout: 10)
        RunLoop.current.run(until: Date().addingTimeInterval(2))
        let attempts = 3
        for attempt in 1...attempts {
            var issues: [String] = []
            do {
                try app.performAccessibilityAudit { issue in
                    let e = issue.element
                    issues.append(
                        "\(issue.compactDescription) [\(issue.detailedDescription)] element type "
                            + "\(e?.elementType.rawValue ?? 0) id '\(e?.identifier ?? "")' label "
                            + "'\(e?.label ?? "")' frame \(e.map { "\($0.frame)" } ?? "-")")
                    return true
                }
                return issues
            } catch let error as NSError
                where error.domain == "com.apple.xcode.xctest.accessibilityAudit" && error.code == -56 && attempt < attempts
            {
                print("audit did not finish in time; running it again: \(error)")
                continue
            } catch {
                return issues + ["audit error: \(error)"]
            }
        }
        return ["audit error: unreachable"]
    }

    // MARK: -

    private func waitFor(_ e: XCUIElement, value: String, timeout: TimeInterval = 5) -> Bool {
        let p = NSPredicate(format: "value == %@", value)
        return XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: p, object: e)], timeout: timeout)
            == .completed
    }

    private func waitNot(_ e: XCUIElement, value: String, timeout: TimeInterval = 5) -> Bool {
        let p = NSPredicate(format: "NOT (value == %@)", value)
        return XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: p, object: e)], timeout: timeout)
            == .completed
    }

    private func waitGone(_ e: XCUIElement, timeout: TimeInterval = 5) -> Bool {
        let p = NSPredicate(format: "exists == false")
        return XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: p, object: e)], timeout: timeout)
            == .completed
    }
}
