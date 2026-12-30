import UIKit
import XCTest

/// Sign-in and Your shows (phase 2 plan Task 11) on the Debug account fixtures (a scripted account
/// server and web sign-in, no network): `signin`, `shows-mixed`, `shows-single`, `shows-empty`,
/// `session-expired`, `signed-out-reconnect`. On an iPad every check runs in landscape and portrait.
final class ShowsUITests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    override func tearDown() {
        XCUIDevice.shared.orientation = .portrait
    }

    private func launch(
        _ fixture: String, theme: String = "dark", extra: [String] = [],
        ready: (XCUIApplication) -> XCUIElement
    ) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-fixture", fixture, "-theme", theme] + extra
        app.launch()
        XCTAssertTrue(ready(app).waitForExistence(timeout: 15), "\(fixture) did not show")
        return app
    }

    private func shows(_ app: XCUIApplication) -> XCUIElement { app.staticTexts["Your shows"] }
    private func signInCard(_ app: XCUIApplication) -> XCUIElement { app.buttons["Google"] }
    private func any(_ app: XCUIApplication, _ id: String) -> XCUIElement { app.descendants(matching: .any)[id] }

    // MARK: - Your shows

    /// The live show first, with the large Join; then the others in the Worker's order.
    func testLiveFirstWithLargeJoin() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch("shows-mixed", ready: { $0.buttons["Join Harbour Lights Live"] })
            let live = app.buttons["Join Harbour Lights Live"]
            let later = app.buttons["Join Late Night Briefing"]
            XCTAssertTrue(later.exists, "(\(o.rawValue))")
            XCTAssertEqual(live.identifier, "join-large")
            XCTAssertEqual(later.identifier, "join-normal")
            XCTAssertGreaterThanOrEqual(live.frame.height, 56, "(\(o.rawValue))")
            XCTAssertGreaterThan(live.frame.width, later.frame.width, "(\(o.rawValue))")
            XCTAssertLessThan(any(app, "show-h1").frame.minY, any(app, "show-h2").frame.minY)
            XCTAssertLessThan(any(app, "show-h2").frame.minY, any(app, "show-h3").frame.minY)
            XCTAssertLessThan(any(app, "show-h3").frame.minY, any(app, "show-r1").frame.minY)
            XCTAssertTrue(app.descendants(matching: .any)["Live"].exists)
            // Not joinable: no Join.
            XCTAssertFalse(app.buttons["Join Sunday Matinee"].exists)
            XCTAssertFalse(app.buttons["Join Rehearsal Room"].exists)
            // The person's name in the top bar.
            XCTAssertTrue(app.staticTexts["Jo Park"].exists)
            app.terminate()
        }
    }

    func testScheduledShowsItsTime() {
        let app = launch("shows-mixed", ready: { $0.buttons["Join Late Night Briefing"] })
        let meta = any(app, "show-meta-h2")
        XCTAssertTrue(meta.label.hasPrefix("Today"), "scheduled today: '\(meta.label)'")
        XCTAssertFalse(any(app, "show-meta-h3").label.hasPrefix("Today"), "a later day reads as its date")
        XCTAssertFalse(any(app, "show-meta-h3").label.isEmpty)
        app.terminate()
    }

    func testOrgNamesOnlyWhenMultiOrg() {
        var app = launch("shows-mixed", ready: { $0.buttons["Join Harbour Lights Live"] })
        XCTAssertTrue(any(app, "show-meta-h1").label.contains("Harbour Lights"))
        XCTAssertTrue(any(app, "show-meta-h2").label.contains("Harbour Lights"))
        XCTAssertEqual(any(app, "show-meta-r1").label, "Riverside Arts")
        app.terminate()

        app = launch("shows-single", ready: { $0.buttons["Join Harbour Lights Live"] })
        for id in ["h1", "h2", "h3", "r1"] {
            let meta = any(app, "show-meta-\(id)")
            if meta.exists {
                XCTAssertFalse(meta.label.contains("Harbour Lights"), "org shown for one org: \(id)")
                XCTAssertFalse(meta.label.contains("Riverside Arts"), "org shown for one org: \(id)")
            }
        }
        XCTAssertFalse(any(app, "show-meta-r1").exists, "an idle show in one org has no meta line")
        app.terminate()
    }

    func testNoShows() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch("shows-empty", ready: { $0.staticTexts["No shows"] })
            XCTAssertTrue(shows(app).exists)
            XCTAssertFalse(app.buttons["join-large"].exists)
            app.terminate()
        }
    }

    /// Your shows is asked again every 10 s while it is on screen (the fixture's second answer adds
    /// "Morning Desk").
    func testRefreshEveryTenSecondsWhileVisible() {
        let app = launch("shows-mixed", ready: { $0.buttons["Join Harbour Lights Live"] })
        let added = any(app, "show-m1")
        XCTAssertFalse(added.exists, "asked again too early")
        RunLoop.current.run(until: Date().addingTimeInterval(5))
        XCTAssertFalse(added.exists, "asked again within 5 s")
        XCTAssertTrue(added.waitForExistence(timeout: 15), "not asked again within 20 s")
        app.terminate()
    }

    /// Join in one tap: the panel of that show.
    func testJoinInOneTap() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch("shows-mixed", ready: { $0.buttons["Join Harbour Lights Live"] })
            app.buttons["Join Harbour Lights Live"].tap()
            XCTAssertTrue(app.buttons["Talk Production"].waitForExistence(timeout: 10), "(\(o.rawValue))")
            XCTAssertTrue(app.staticTexts["Harbour Lights Live"].exists)
            app.terminate()
        }
    }

    /// Behaviour, not layout: one orientation (the layout tests and the audit cover both).
    func testSignOutGoesToSignIn() {
        let app = launch("shows-mixed", ready: { $0.buttons["Join Harbour Lights Live"] })
        app.buttons["Sign out"].tap()
        XCTAssertTrue(signInCard(app).waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["Microsoft"].exists)
        app.terminate()
    }

    /// Sign out in the panel's settings sheet: asks, leaves the show, and goes to the sign-in card.
    func testSignOutInSettings() {
        let app = launch("shows-mixed", ready: { $0.buttons["Join Harbour Lights Live"] })
        app.buttons["Join Harbour Lights Live"].tap()
        XCTAssertTrue(app.buttons["Talk Production"].waitForExistence(timeout: 10))
        app.buttons["Settings"].tap()
        let signOut = app.buttons["sign-out"]
        XCTAssertTrue(signOut.waitForExistence(timeout: 5))
        signOut.tap()
        let alert = app.alerts["Sign out?"]
        XCTAssertTrue(alert.waitForExistence(timeout: 5))
        alert.buttons["Sign out"].tap()
        XCTAssertTrue(signInCard(app).waitForExistence(timeout: 10))
        app.terminate()
    }

    // MARK: - Sign in

    func testSignInShowsYourShows() {
        let app = launch("signin", ready: { $0.buttons["Google"] })
        XCTAssertTrue(app.staticTexts["Sign in"].exists)
        app.buttons["Google"].tap()
        XCTAssertTrue(app.buttons["Join Harbour Lights Live"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.staticTexts["Jo Park"].exists)
        app.terminate()
    }

    func testFailedSignIn() {
        let app = launch("signin", extra: ["-fixture-signin", "failed"], ready: { $0.buttons["Microsoft"] })
        app.buttons["Microsoft"].tap()
        XCTAssertTrue(app.staticTexts["Sign-in failed"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.buttons["Google"].exists, "the retry is the same two buttons")
        app.terminate()
    }

    func testCancelledSignInStays() {
        let app = launch("signin", extra: ["-fixture-signin", "cancel"], ready: { $0.buttons["Google"] })
        app.buttons["Google"].tap()
        RunLoop.current.run(until: Date().addingTimeInterval(2))
        XCTAssertTrue(app.staticTexts["Sign in"].exists)
        XCTAssertFalse(app.staticTexts["Sign-in failed"].exists)
        app.terminate()
    }

    /// The guest link on the sign-in card: JOIN goes to the guest join with the link.
    func testGuestLinkFromSignIn() {
        let app = launch("signin", ready: { $0.buttons["Google"] })
        let field = app.textFields["Guest link"]
        field.tap()
        field.typeText("https://connect.corevideo.io/j#fixturefixturefixture00")
        app.buttons["signin.join"].tap()
        XCTAssertTrue(app.textFields["Name"].waitForExistence(timeout: 5))
        app.terminate()
    }

    /// An `/app/signed-in` URL that reaches the app outside its own sign-in session is ignored: no
    /// redeem, no sign-in, nothing pasted into the guest link.
    func testStrayCallbackIgnored() {
        let stray = "https://connect.corevideo.io/app/signed-in?code=\(String(repeating: "c", count: 43))&state=\(String(repeating: "s", count: 43))"
        let app = launch("signin", extra: ["-fixture-open-link", stray], ready: { $0.buttons["Google"] })
        RunLoop.current.run(until: Date().addingTimeInterval(3))
        XCTAssertTrue(app.staticTexts["Sign in"].exists)
        XCTAssertFalse(shows(app).exists)
        XCTAssertFalse(app.staticTexts["Link not valid"].exists)
        XCTAssertFalse(text(app.textFields["Guest link"]).contains("signed-in"))
        app.terminate()
    }

    // MARK: - Ended sessions

    /// `fetch_me` answers SignedOut (12 h idle, revoked): the sign-in card.
    func testExpiredSessionShowsSignIn() {
        let app = launch("session-expired", ready: { $0.buttons["Google"] })
        XCTAssertFalse(shows(app).exists)
        app.terminate()
    }

    /// `Stopped { SignedOut }` mid-reconnect: the panel's "Signed out" bar with "Sign in".
    func testSignedOutMidReconnectShowsBar() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch("signed-out-reconnect", ready: { $0.buttons["Sign in"] })
            XCTAssertTrue(app.staticTexts["Signed out"].exists, "(\(o.rawValue))")
            XCTAssertTrue(app.buttons["Talk Production"].exists, "the panel stays under the bar")
            app.buttons["Sign in"].tap()
            XCTAssertTrue(signInCard(app).waitForExistence(timeout: 5), "(\(o.rawValue))")
            app.terminate()
        }
    }

    /// Fix round 1 (review I1): a signed-in Join refused as signed out before it is live shows the
    /// sign-in card with "Signed out" (the web's "Signed out" card leading to Sign in).
    func testSignedOutBeforeLiveShowsSignedOut() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch("signed-out-before-live", ready: { $0.staticTexts["Signed out"] })
            XCTAssertTrue(signInCard(app).exists, "(\(o.rawValue))")
            XCTAssertFalse(app.buttons["Talk Production"].exists, "the panel showed")
            app.terminate()
        }
    }

    // MARK: - Accessibility

    /// Every account screen, dark and light, at the default text size and at Dynamic Type XL.
    func testAccessibilityAuditAccountScreens() {
        continueAfterFailure = true
        let screens: [(String, [String], (XCUIApplication) -> XCUIElement)] = [
            ("signin", [], { $0.buttons["Google"] }),
            ("signin", ["-fixture-signin-status", "failed"], { $0.staticTexts["Sign-in failed"] }),
            ("signin", ["-fixture-guest-form", "YES"], { $0.buttons["Back"] }),
            ("shows-mixed", [], { $0.buttons["Join Harbour Lights Live"] }),
            ("shows-single", [], { $0.buttons["Join Harbour Lights Live"] }),
            ("shows-empty", [], { $0.staticTexts["No shows"] }),
            ("signed-out-reconnect", [], { $0.buttons["Sign in"] }),
            ("signed-out-before-live", [], { $0.staticTexts["Signed out"] }),
        ]
        let sizes: [(String, [String])] = [
            ("default", []),
            ("XL", ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryXL"]),
        ]
        for o in orientations {
            XCUIDevice.shared.orientation = o
            for (fixture, extra, ready) in screens {
                for theme in ["dark", "light"] {
                    for (size, args) in sizes {
                        let app = launch(fixture, theme: theme, extra: extra + args, ready: ready)
                        let issues = audit(app)
                        if !issues.isEmpty {
                            print(app.debugDescription)
                        }
                        XCTAssertTrue(
                            issues.isEmpty,
                            "audit \(fixture) \(extra) \(theme) \(size) \(o.rawValue):\n" + issues.joined(separator: "\n"))
                        app.terminate()
                    }
                }
            }
        }
    }
}
