import UIKit
import XCTest

/// The pro panel (Task 10) on UI fixtures: keys row (Reply, All talk, IFB), calls, call signal,
/// feeds, tally and torch, the crew's Mic off, the mic-killed bar, the Comms ear. Debug fixtures
/// (`Fixtures.swift`) emulate the core's panel model on a `PreviewClient`; every fixture launch
/// starts from cleared fixture defaults unless `-fixture-keep-defaults YES` is passed. On an iPad
/// every check runs in landscape and in portrait.
final class ProPanelUITests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    override func tearDown() {
        XCUIDevice.shared.orientation = .portrait
    }

    private func launch(
        _ fixture: String, theme: String = "dark", extra: [String] = [],
        ready: (XCUIApplication) -> XCUIElement = { $0.buttons["Talk Production"] }
    ) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-fixture", fixture, "-theme", theme] + extra
        app.launch()
        XCTAssertTrue(ready(app).waitForExistence(timeout: 15), "\(fixture) did not show")
        return app
    }

    private func any(_ app: XCUIApplication, _ id: String) -> XCUIElement {
        app.descendants(matching: .any)[id]
    }

    /// Something whose label or value contains `s`.
    private func showing(_ app: XCUIApplication, _ s: String) -> XCUIElement {
        app.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@ OR value CONTAINS %@", s, s)).firstMatch
    }

    /// Scrolls the scroll view holding `e` until `e` can be touched (the iPhone strip list scrolls
    /// under the dock; the iPad grid scrolls beside the sidebar).
    private func reveal(_ e: XCUIElement, in app: XCUIApplication) {
        guard e.waitForExistence(timeout: 5) else { return }
        let holder = app.scrollViews.containing(NSPredicate(format: "identifier == %@", e.identifier)).firstMatch
        var n = 0
        while !e.isHittable && n < 6 {
            holder.swipeUp()
            n += 1
        }
    }

    // MARK: - Keys row

    /// Reply binds at the press: the target moving during the hold (the fixture moves it to Owen
    /// Price on Director 0.3 s into the first press) neither keys Director nor leaves Production on.
    func testReplyBindsAtPressAndReleasesSameKey() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch("panel-pro")
            let reply = app.buttons["Reply"]
            XCTAssertTrue(reply.exists)
            XCTAssertTrue(reply.isEnabled)
            XCTAssertTrue(text(reply).contains("Maya Okafor"), "reply target (\(o.rawValue)): \(text(reply))")
            reply.press(forDuration: 1.2)
            XCTAssertTrue(waitFor(reply, valueContains: "Owen Price"), "target did not move (\(o.rawValue))")
            XCTAssertEqual(text(app.buttons["Talk Production"]), "", "the release missed the key the press held")
            XCTAssertEqual(text(app.buttons["Talk Director"]), "", "the moved target was keyed")
            // A tap binds to the target now and latches, as a tap on that strip's key.
            reply.tap()
            XCTAssertTrue(waitFor(app.buttons["Talk Director"], value: "Latched"), "(\(o.rawValue))")
            XCTAssertEqual(text(app.buttons["Talk Production"]), "")
            app.terminate()
        }
    }

    /// All talk: a tap or a hold of any length (well past 1.5 s) never stays on; a double tap
    /// latches; a tap unlatches. The double tap is two `tap()`s inside a window widened to 3 s
    /// (`-all-double-tap-gap`): on the CI simulator SwiftUI does not always call `onEnded` for the
    /// taps of an XCUITest `doubleTap()`, and a touch that ends without a lift never latches. The
    /// shipped 0.35 s window is an owner check on a real iPhone.
    func testAllTalkHoldReleasesAndDoubleTapLatches() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch("panel-pro", extra: ["-all-double-tap-gap", "3"])
            let all = app.buttons["All talk"]
            XCTAssertTrue(all.exists)
            all.tap()
            RunLoop.current.run(until: Date().addingTimeInterval(0.6))
            XCTAssertEqual(text(all), "", "a tap latched all talk (\(o.rawValue))")
            all.press(forDuration: 2.5)
            RunLoop.current.run(until: Date().addingTimeInterval(0.5))
            XCTAssertEqual(text(all), "", "a long hold stayed on after the lift (\(o.rawValue))")
            all.tap()
            all.tap()
            XCTAssertTrue(waitFor(all, value: "Latched"), "a double tap did not latch (\(o.rawValue))")
            RunLoop.current.run(until: Date().addingTimeInterval(0.6))
            all.tap()
            XCTAssertTrue(waitNot(all, value: "Latched"), "a tap did not unlatch (\(o.rawValue))")
            app.terminate()
        }
    }

    /// A tap and then a hold within the double-tap gap is not a double tap: the hold stays
    /// momentary and releases on lift (`-all-double-tap-gap 3` covers XCUITest's gap between gestures).
    func testAllTalkTapThenHoldReleasesOnLift() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch("panel-pro", extra: ["-all-double-tap-gap", "3"])
            let all = app.buttons["All talk"]
            all.tap()
            all.press(forDuration: 1.5)
            RunLoop.current.run(until: Date().addingTimeInterval(0.5))
            XCTAssertEqual(text(all), "", "a tap then a hold latched all talk (\(o.rawValue))")
            // Two taps inside the widened gap still latch.
            all.tap()
            all.tap()
            XCTAssertTrue(waitFor(all, value: "Latched"), "a double tap did not latch (\(o.rawValue))")
            app.terminate()
        }
    }

    /// A controller's mic kill 0.5 s into an All talk hold: All talk is off after the lift and
    /// stays off, and the kill bar shows (nothing latches it again).
    func testMicKillDuringAllHoldLeavesAllTalkOff() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch("panel-pro", extra: ["-fixture-kill-on-all-press", "YES"])
            let all = app.buttons["All talk"]
            all.press(forDuration: 2.5)
            RunLoop.current.run(until: Date().addingTimeInterval(1.0))
            XCTAssertEqual(text(all), "", "All talk on after the kill (\(o.rawValue))")
            XCTAssertTrue(app.staticTexts["Mic off"].exists, "no kill bar (\(o.rawValue))")
            app.terminate()
        }
    }

    /// A key held while the layout is rebuilt (rotation, Split View: here the fixture rebuilds the
    /// panel 0.7 s into the hold) is released, never left keyed.
    func testHeldKeyReleasesWhenTheLayoutIsRebuilt() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch("panel-pro", extra: ["-fixture-rebuild-on-press", "YES"])
            app.buttons["Talk Camera"].press(forDuration: 2.0)
            RunLoop.current.run(until: Date().addingTimeInterval(0.5))
            let talk = app.buttons["Talk Camera"]
            XCTAssertTrue(talk.waitForExistence(timeout: 5))
            XCTAssertEqual(text(talk), "", "the key stayed keyed after its view went (\(o.rawValue))")
            app.terminate()
        }
    }

    /// Two keys held, one key's view goes away (the node ends the call while its TALK is held and
    /// another finger holds IFB Alex): only that key is let go; IFB Alex stays keyed.
    func testEndedCallKeepsTheOtherHeldKey() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch(
                "panel-pro",
                extra: [
                    "-fixture-active-call", "YES", "-fixture-second-finger-ifb", "YES",
                    "-fixture-end-call-on-press", "YES",
                ])
            let call = app.buttons["Talk to Maya Okafor"]
            XCTAssertTrue(call.waitForExistence(timeout: 5), "(\(o.rawValue))")
            call.press(forDuration: 2.0)
            XCTAssertTrue(waitGone(call), "the call did not end (\(o.rawValue))")
            let alex = app.buttons["IFB Alex"]
            XCTAssertTrue(
                text(alex).contains("Talking"),
                "the other held key was released with the call (\(o.rawValue)): \(text(alex))")
            app.terminate()
        }
    }

    /// A quick press whose view is rebuilt within 260 ms (0.05 s here) is released, never latched:
    /// the teardown is that key's `Cancel`, which the core never reads as a tap.
    func testQuickPressDuringARebuildReleasesNeverLatches() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch(
                "panel-pro", extra: ["-fixture-rebuild-on-press", "YES", "-fixture-rebuild-delay", "0.05"])
            app.buttons["Talk Camera"].press(forDuration: 0.2)
            RunLoop.current.run(until: Date().addingTimeInterval(0.5))
            let talk = app.buttons["Talk Camera"]
            XCTAssertTrue(talk.waitForExistence(timeout: 5))
            XCTAssertEqual(text(talk), "", "a rebuild during a quick press latched the key (\(o.rawValue))")
            app.terminate()
        }
    }

    /// The second press of an All talk double tap is torn down 0.05 s in (the fixture rebuilds the
    /// panel, as a rotation or Split View): All talk is released, never latched.
    func testAllTalkSecondPressDuringARebuildNeverLatches() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch(
                "panel-pro",
                extra: [
                    "-all-double-tap-gap", "3", "-fixture-rebuild-on-second-all-press", "YES",
                    "-fixture-rebuild-delay", "0.05",
                ])
            app.buttons["All talk"].tap()
            app.buttons["All talk"].press(forDuration: 0.2)
            RunLoop.current.run(until: Date().addingTimeInterval(0.5))
            let all = app.buttons["All talk"]
            XCTAssertTrue(all.waitForExistence(timeout: 5))
            XCTAssertEqual(text(all), "", "a rebuild during the second tap latched All talk (\(o.rawValue))")
            app.terminate()
        }
    }

    /// IFB keys carry the talent's name (the IFB's own name is the value); hold only.
    func testIfbKeyNamedByTalent() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch("panel-pro")
            let alex = app.buttons["IFB Alex"]
            XCTAssertTrue(alex.exists, "(\(o.rawValue))")
            XCTAssertTrue(text(alex).contains("Host"), text(alex))
            XCTAssertTrue(app.buttons["IFB Dr. Kemi"].exists)
            alex.tap()
            RunLoop.current.run(until: Date().addingTimeInterval(0.5))
            XCTAssertFalse(text(alex).contains("Latched"), "a tap latched an IFB (\(o.rawValue))")
            alex.press(forDuration: 1.0)
            RunLoop.current.run(until: Date().addingTimeInterval(0.5))
            XCTAssertFalse(text(alex).contains("Talking"), "the IFB stayed keyed (\(o.rawValue))")
            app.terminate()
        }
    }

    // MARK: - Calls

    /// The call rings as a card over the live panel (a key still works while it rings), reads
    /// "Answering" until the node makes it active, then has its talk key and Hang up; Decline ends it.
    func testIncomingCallRingsAndAnswers() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            var app = launch("panel-ringing", extra: ["-fixture-answer-delay", "5"]) { $0.buttons["Answer"] }
            XCTAssertTrue(app.staticTexts["Maya Okafor"].exists, "caller (\(o.rawValue))")
            XCTAssertTrue(app.buttons["Decline"].exists)
            let production = app.buttons["Talk Production"]
            XCTAssertTrue(production.exists, "the panel is not there while it rings (\(o.rawValue))")
            production.tap()
            XCTAssertTrue(waitFor(production, value: "Latched"), "a key did not work while ringing (\(o.rawValue))")
            app.buttons["Answer"].tap()
            let answering = app.descendants(matching: .any)
                .matching(NSPredicate(format: "label == 'Answering'")).firstMatch
            XCTAssertTrue(answering.waitForExistence(timeout: 4), "the call vanished after Answer (\(o.rawValue))")
            let talk = app.buttons["Talk to Maya Okafor"]
            XCTAssertTrue(talk.waitForExistence(timeout: 10), "no call key (\(o.rawValue))")
            XCTAssertFalse(app.buttons["Answer"].exists)
            RunLoop.current.run(until: Date().addingTimeInterval(1))
            talk.tap()
            XCTAssertTrue(waitFor(talk, value: "Latched"), "call key tap did not latch (\(o.rawValue))")
            app.buttons["Hang up"].tap()
            XCTAssertTrue(waitGone(talk), "hang up left the call (\(o.rawValue))")
            app.terminate()

            app = launch("panel-ringing") { $0.buttons["Decline"] }
            app.buttons["Decline"].tap()
            // 15 s: a loaded CI simulator took over 4 s per element query (run 52451098817).
            XCTAssertTrue(waitGone(app.buttons["Answer"], timeout: 15), "Decline did not end the call (\(o.rawValue))")
            XCTAssertFalse(app.buttons["Talk to Maya Okafor"].exists)
            XCTAssertTrue(app.buttons["Talk Production"].exists)
            app.terminate()
        }
    }

    /// The core's 30 s ring timeout stops the tone only: the call still rings until the node ends
    /// it, and can be answered (the fixture times the ring out after 2 s).
    func testIncomingCallStaysAnswerableAfterTheRingTimeout() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch("panel-ringing", extra: ["-fixture-ring-timeout", "2"]) { $0.buttons["Answer"] }
            RunLoop.current.run(until: Date().addingTimeInterval(4))
            XCTAssertTrue(app.buttons["Answer"].exists, "the call vanished at the ring timeout (\(o.rawValue))")
            XCTAssertTrue(app.buttons["Decline"].exists)
            app.buttons["Answer"].tap()
            XCTAssertTrue(app.buttons["Talk to Maya Okafor"].waitForExistence(timeout: 8), "(\(o.rawValue))")
            app.terminate()
        }
    }

    /// A received call signal flashes its strip (3 s), then holds until the strip is tapped. Under
    /// Reduce Motion the flash is a static highlight.
    func testCallSignalFlashThenHeldUntilTapped() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            var app = launch("panel-pro", extra: ["-fixture-signal-flash", "8"])
            let strip = any(app, "strip-2")
            XCTAssertTrue(waitFor(strip, value: "Flashing", timeout: 5), "no flash (\(o.rawValue)): \(text(strip))")
            XCTAssertTrue(showing(app, "Call · Owen Price").exists, "(\(o.rawValue))")
            XCTAssertTrue(waitFor(strip, value: "Held", timeout: 15), "did not hold (\(o.rawValue))")
            XCTAssertTrue(showing(app, "Call · Owen Price").exists, "the hold dropped the caller")
            any(app, isPad ? "head-2" : "listen-2").tap()
            XCTAssertTrue(waitNot(strip, value: "Held"), "a tap did not acknowledge (\(o.rawValue))")
            XCTAssertFalse(showing(app, "Call · Owen Price").exists)
            app.terminate()

            app = launch("panel-pro", extra: ["-reduce-motion", "YES", "-fixture-signal-flash", "8"])
            XCTAssertTrue(
                waitFor(any(app, "strip-2"), value: "Highlighted", timeout: 5),
                "Reduce Motion still flashes (\(o.rawValue))")
            app.terminate()
        }
    }

    // MARK: - Feeds

    func testFeedListenLevelAndNoSource() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch("panel-pro")
            let listen = any(app, "feed-listen-1")
            reveal(listen, in: app)
            XCTAssertTrue(listen.exists, "(\(o.rawValue))")
            XCTAssertEqual(listen.label, "Listen Program")
            XCTAssertEqual(text(listen), "50")
            listen.tap()
            XCTAssertTrue(waitFor(listen, value: "Off"), "(\(o.rawValue))")
            listen.tap()
            XCTAssertTrue(waitFor(listen, value: "50"))
            let level = any(app, "feed-level-1")
            reveal(level, in: app)
            // iPhone: a sideways drag on the feed's name area; iPad: a drag along the level bar.
            level.coordinate(withNormalizedOffset: CGVector(dx: 0.3, dy: 0.5))
                .press(forDuration: 0.1, thenDragTo: level.coordinate(withNormalizedOffset: CGVector(dx: 0.95, dy: 0.5)))
            XCTAssertTrue(waitNot(listen, value: "50"), "level did not move (\(o.rawValue))")
            XCTAssertTrue(showing(app, "No source").exists, "feed without a source (\(o.rawValue))")
            app.terminate()
        }
    }

    // MARK: - Tally and torch

    /// Program: the edge and the "On air" chip; no signal: the dashed "No signal" chip and never a
    /// colour (no edge).
    func testTallyProgramEdgeAndChip() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            var app = launch("panel-tally-program")
            let program = any(app, "tally-program-edge")
            XCTAssertTrue(program.exists, "(\(o.rawValue))")
            XCTAssertEqual(program.label, "On air")
            app.terminate()

            app = launch("panel-tally-nosignal")
            let none = any(app, "tally-nosignal")
            XCTAssertTrue(none.exists, "(\(o.rawValue))")
            XCTAssertEqual(none.label, "No signal")
            XCTAssertFalse(any(app, "tally-nosignal-edge").exists, "a colour on no signal")
            app.terminate()
        }
    }

    /// The torch lights on program only once it is switched on in Settings; never on no signal.
    func testTorchOnlyWhenEnabled() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            var app = launch("panel-tally-program")
            XCTAssertTrue(any(app, "tally-program-edge").exists, "torch lit by default (\(o.rawValue))")
            app.buttons["Settings"].tap()
            let torch = app.switches["Torch"]
            XCTAssertTrue(torch.waitForExistence(timeout: 5))
            XCTAssertEqual(text(torch), "0")
            torch.coordinate(withNormalizedOffset: CGVector(dx: 0.92, dy: 0.5)).tap()
            XCTAssertTrue(waitFor(torch, value: "1"), "(\(o.rawValue))")
            torch.swipeDown(velocity: .fast)
            XCTAssertTrue(any(app, "tally-program-edge-torch").waitForExistence(timeout: 5), "(\(o.rawValue))")
            app.terminate()

            // Kept on, and the tally has no signal: never lit.
            app = launch("panel-tally-nosignal", extra: ["-fixture-keep-defaults", "YES"])
            XCTAssertTrue(any(app, "tally-nosignal").exists)
            XCTAssertFalse(any(app, "tally-nosignal-torch").exists)
            app.terminate()
        }
    }

    // MARK: - Crew and mic kill

    func testControllerMicKillFromCrewRow() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            let app = launch("panel-pro")
            let kill = app.buttons["Mic off Owen Price"]
            reveal(kill, in: app)
            XCTAssertTrue(kill.exists, "(\(o.rawValue))")
            XCTAssertFalse(kill.isSelected)
            XCTAssertTrue(app.buttons["Call Owen Price"].exists)
            kill.tap()
            XCTAssertTrue(waitFor(kill, selected: true), "no kill confirmation (\(o.rawValue))")
            XCTAssertTrue(waitFor(kill, selected: false, timeout: 8), "the confirmation stayed")
            app.terminate()
        }
    }

    func testKilledBarClearsOnNextPress() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            var app = launch("panel-killed")
            XCTAssertTrue(app.staticTexts["Mic off"].exists, "(\(o.rawValue))")
            XCTAssertTrue(showing(app, "Owen Price").exists)
            app.buttons["Talk Camera"].tap()
            XCTAssertTrue(waitGone(app.staticTexts["Mic off"]), "the next press kept the bar (\(o.rawValue))")
            app.terminate()

            app = launch("panel-killed")
            app.buttons["OK"].tap()
            XCTAssertTrue(waitGone(app.staticTexts["Mic off"]), "OK kept the bar (\(o.rawValue))")
            app.terminate()
        }
    }

    // MARK: - Comms ear

    /// Left survives a relaunch, and the fixture's client refuses the join (no panel) unless
    /// `set_ear(.left)` reached it before the join.
    func testEarPersistsAndReachesCore() {
        for o in orientations {
            XCUIDevice.shared.orientation = o
            var app = launch("panel-pro")
            XCTAssertTrue(app.buttons["Both"].isSelected, "(\(o.rawValue))")
            app.buttons["Left"].tap()
            XCTAssertTrue(waitFor(app.buttons["Left"], selected: true))
            XCTAssertFalse(app.buttons["Both"].isSelected)
            app.terminate()

            app = launch(
                "panel-pro", extra: ["-fixture-keep-defaults", "YES", "-fixture-expect-ear", "left"])
            XCTAssertTrue(app.buttons["Left"].isSelected, "Left did not survive a relaunch (\(o.rawValue))")
            app.terminate()

            app = launch("panel-pro")
            XCTAssertTrue(app.buttons["Both"].isSelected)
            app.terminate()
        }
    }

    // MARK: - Accessibility

    /// Every Task 10 fixture, dark and light, at the default text size and at Dynamic Type XL.
    func testAccessibilityAuditProPanel() {
        continueAfterFailure = true
        let fixtures: [(String, (XCUIApplication) -> XCUIElement)] = [
            ("panel-pro", { $0.buttons["Talk Production"] }),
            ("panel-tally-program", { $0.buttons["Talk Production"] }),
            ("panel-tally-nosignal", { $0.buttons["Talk Production"] }),
            ("panel-killed", { $0.buttons["Talk Production"] }),
            ("panel-ringing", { $0.buttons["Answer"] }),
        ]
        let sizes: [(String, [String])] = [
            ("default", []),
            ("XL", ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryXL"]),
        ]
        for o in orientations {
            XCUIDevice.shared.orientation = o
            for (fixture, ready) in fixtures {
                for theme in ["dark", "light"] {
                    for (size, args) in sizes {
                        let app = launch(fixture, theme: theme, extra: args, ready: ready)
                        // panel-pro flashes a call signal for 3 s: audit the settled panel.
                        let issues = audit(app, settle: 4)
                        if !issues.isEmpty {
                            print(app.debugDescription)
                        }
                        XCTAssertTrue(
                            issues.isEmpty,
                            "audit \(fixture) \(theme) \(size) \(o.rawValue):\n" + issues.joined(separator: "\n"))
                        app.terminate()
                    }
                }
            }
        }
    }
}
