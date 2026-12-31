import ConnectCore
import XCTest

@testable import ConnectKit

/// The audio session logic (plan Task 9, Review Focus 2, 3 and 6) against a fake client, engine and
/// session.
@MainActor
final class InterruptionTests: XCTestCase {
    private func assertBefore(
        _ a: String, _ b: String, _ log: CallLog, file: StaticString = #filePath, line: UInt = #line
    ) {
        guard let ia = log.index(a), let ib = log.index(b) else {
            XCTFail("missing \(a) or \(b) in \(log.entries)", file: file, line: line)
            return
        }
        XCTAssertLessThan(ia, ib, "\(a) not before \(b): \(log.entries)", file: file, line: line)
    }

    func testStartReportsMicRouteAndStartsUnit() {
        let rig = Rig(decision: .headset)
        rig.audio.start(micPermission: .granted)
        XCTAssertEqual(rig.audio.status, .running)
        XCTAssertEqual(
            rig.log.entries,
            [
                "mic(true)", "session.activate", "route(headset,false)", "engine.start(headset)", "session.latency",
                "interrupted(false)",
            ])
    }

    /// Final review I1: a call during a show, Leave during the call (audio stops, the `.ended`
    /// is never heard), then a join after the call. The running unit tells the core the
    /// interruption is over, so the member can talk.
    func testStartAfterAStopDuringAnInterruptionReportsItEnded() {
        let rig = Rig()
        rig.audio.start(micPermission: .granted)
        rig.audio.interruptionBegan()
        rig.audio.stop()
        rig.audio.interruptionEnded(shouldResume: true)
        XCTAssertEqual(rig.audio.status, .idle)
        rig.log.clear()
        rig.audio.start(micPermission: .granted)
        XCTAssertEqual(rig.audio.status, .running)
        XCTAssertEqual(rig.log.count("interrupted(false)"), 1)
        assertBefore("engine.start(headset)", "interrupted(false)", rig.log)
    }

    /// The same join while the call still holds the session: the start is refused, the core stays
    /// listen-only and the member gets Resume. Never `interrupted(false)` without a running unit.
    func testStartDuringAnInterruptionStaysInterrupted() {
        let rig = Rig()
        rig.audio.start(micPermission: .granted)
        rig.audio.interruptionBegan()
        rig.audio.stop()
        rig.log.clear()
        rig.session.failActivations = 1
        rig.audio.start(micPermission: .granted)
        XCTAssertEqual(rig.audio.status, .resumeNeeded)
        XCTAssertEqual(rig.log.count("interrupted(true)"), 1)
        XCTAssertEqual(rig.log.count("interrupted(false)"), 0)
    }

    /// A unit that will not start (the session activated) is the same: listen-only, no `false`.
    func testStartWithAFailedUnitStaysInterrupted() {
        let rig = Rig()
        rig.engine.failStarts = 1
        rig.audio.start(micPermission: .granted)
        XCTAssertEqual(rig.audio.status, .resumeNeeded)
        XCTAssertEqual(rig.log.count("interrupted(true)"), 1)
        XCTAssertEqual(rig.log.count("interrupted(false)"), 0)
    }

    func testInterruptionBeganReleasesKeysBeforeTheUnitStops() {
        let rig = Rig()
        rig.audio.start(micPermission: .granted)
        rig.log.clear()
        rig.audio.interruptionBegan()
        XCTAssertEqual(rig.log.entries, ["interrupted(true)", "engine.stop"])
        XCTAssertEqual(rig.audio.status, .interrupted)
    }

    func testInterruptionEndedWithShouldResumeReactivates() {
        let rig = Rig()
        rig.audio.start(micPermission: .granted)
        rig.audio.interruptionBegan()
        rig.log.clear()
        rig.audio.interruptionEnded(shouldResume: true)
        XCTAssertEqual(rig.audio.status, .running)
        assertBefore("session.activate", "engine.start(headset)", rig.log)
        assertBefore("engine.start(headset)", "interrupted(false)", rig.log)
    }

    func testInterruptionEndedWithoutShouldResumeStillReactivates() {
        let rig = Rig()
        rig.audio.start(micPermission: .granted)
        rig.audio.interruptionBegan()
        rig.log.clear()
        rig.audio.interruptionEnded(shouldResume: false)
        XCTAssertEqual(rig.audio.status, .running)
        XCTAssertEqual(rig.log.count("session.activate"), 1)
        XCTAssertEqual(rig.log.count("interrupted(false)"), 1)
    }

    func testBackgroundRefusalRetriesOnceOnForegroundThenResume() {
        let rig = Rig()
        rig.audio.start(micPermission: .granted)
        rig.audio.setForeground(false)
        rig.audio.interruptionBegan()
        rig.session.failActivations = 2
        rig.log.clear()

        // The call ends while locked: iOS refuses to reactivate in the background.
        rig.audio.interruptionEnded(shouldResume: true)
        XCTAssertEqual(rig.audio.status, .resumeNeeded)
        XCTAssertTrue(rig.audio.resumeNeeded)
        XCTAssertEqual(rig.log.count("interrupted(false)"), 0, "the core stays listen-only")

        // Unlock: one automatic retry (refused again here).
        rig.audio.setForeground(true)
        XCTAssertEqual(rig.log.count("session.activate.failed"), 2)
        XCTAssertEqual(rig.audio.status, .resumeNeeded)

        // No second automatic retry: the UI offers "Resume".
        rig.audio.setForeground(false)
        rig.audio.setForeground(true)
        XCTAssertEqual(rig.log.count("session.activate.failed"), 2)
        XCTAssertEqual(rig.log.count("session.activate"), 0)

        rig.audio.resume()
        XCTAssertEqual(rig.audio.status, .running)
        XCTAssertEqual(rig.log.count("session.activate"), 1)
        assertBefore("engine.start(headset)", "interrupted(false)", rig.log)
    }

    func testForegroundRetrySucceeds() {
        let rig = Rig()
        rig.audio.start(micPermission: .granted)
        rig.audio.setForeground(false)
        rig.audio.interruptionBegan()
        rig.log.clear()
        rig.session.failActivations = 1
        rig.audio.interruptionEnded(shouldResume: true)
        XCTAssertEqual(rig.audio.status, .resumeNeeded)
        rig.audio.setForeground(true)
        XCTAssertEqual(rig.audio.status, .running)
        XCTAssertEqual(rig.log.count("interrupted(false)"), 1)
    }

    /// iOS may never deliver `.ended` (the app was suspended during the call): coming back to the
    /// foreground reactivates once.
    func testBeganWithoutEndedReactivatesOnForeground() {
        let rig = Rig()
        rig.audio.start(micPermission: .granted)
        rig.audio.setForeground(false)
        rig.audio.interruptionBegan()
        rig.log.clear()
        rig.audio.setForeground(true)
        XCTAssertEqual(rig.audio.status, .running)
        XCTAssertEqual(
            rig.log.entries,
            ["session.activate", "engine.start(headset)", "session.latency", "interrupted(false)"])
    }

    /// The same, refused (the call is still holding the session): Resume, never a dead end.
    func testBeganWithoutEndedRefusedOnForegroundOffersResume() {
        let rig = Rig()
        rig.audio.start(micPermission: .granted)
        rig.audio.setForeground(false)
        rig.audio.interruptionBegan()
        rig.log.clear()
        rig.session.failActivations = 1
        rig.audio.setForeground(true)
        XCTAssertEqual(rig.audio.status, .resumeNeeded)
        XCTAssertEqual(rig.log.count("interrupted(false)"), 0)
        rig.audio.resume()
        XCTAssertEqual(rig.audio.status, .running)
        XCTAssertEqual(rig.log.count("interrupted(false)"), 1)
    }

    /// An `.ended` that arrives after the foreground reactivation changes nothing.
    func testLateEndedAfterForegroundResumeIsHarmless() {
        let rig = Rig()
        rig.audio.start(micPermission: .granted)
        rig.audio.setForeground(false)
        rig.audio.interruptionBegan()
        rig.audio.setForeground(true)
        rig.log.clear()
        rig.audio.interruptionEnded(shouldResume: true)
        XCTAssertEqual(rig.log.entries, [])
        XCTAssertEqual(rig.audio.status, .running)
    }

    func testMediaServicesLostReleasesKeysUntilTheReset() {
        let rig = Rig()
        rig.audio.start(micPermission: .granted)
        rig.log.clear()
        rig.audio.mediaServicesLost()
        XCTAssertEqual(rig.log.entries, ["interrupted(true)", "engine.stop"])
        XCTAssertEqual(rig.audio.status, .interrupted)
        rig.log.clear()
        rig.audio.mediaServicesReset()
        XCTAssertEqual(
            rig.log.entries,
            ["engine.stop", "session.activate", "engine.start(headset)", "session.latency", "interrupted(false)"])
    }

    func testOldDeviceUnavailableReportsLostRouteBeforeRebuild() {
        let rig = Rig(decision: .headset)
        rig.audio.start(micPermission: .granted)
        rig.log.clear()
        // Headset unplugged while latched: iOS now reports the built-in speaker.
        rig.session.decision = .speaker
        rig.audio.routeChanged(reason: .oldDeviceUnavailable)
        XCTAssertEqual(
            rig.log.entries,
            ["route(speaker,true)", "session.mode(voiceChat)", "engine.rebuild(speaker,true)", "session.latency"])
        XCTAssertEqual(rig.audio.decision, .speaker)
        XCTAssertEqual(rig.audio.status, .running)
    }

    func testNewDeviceReleasesKeysBeforeRebuild() {
        let rig = Rig(decision: .speaker)
        rig.audio.start(micPermission: .granted)
        rig.log.clear()
        rig.session.decision = .headset
        rig.audio.routeChanged(reason: .newDeviceAvailable)
        XCTAssertEqual(
            rig.log.entries,
            [
                "route(headset,false)", "input(releaseAll)", "session.mode(standard)",
                "engine.rebuild(headset,false)", "session.latency",
            ])
    }

    func testRouteChangeThatKeepsTheDecisionOnlyReportsLatency() {
        let rig = Rig(decision: .headset)
        rig.audio.start(micPermission: .granted)
        rig.log.clear()
        rig.audio.routeChanged(reason: .categoryChange)
        rig.audio.routeChanged(reason: .routeConfigurationChange)
        XCTAssertEqual(rig.log.entries, ["session.latency", "session.latency"])
    }

    func testRouteChangeNeverRejoins() {
        let rig = Rig(decision: .headset)
        rig.audio.start(micPermission: .granted)
        rig.session.decision = .bluetooth
        rig.audio.routeChanged(reason: .oldDeviceUnavailable)
        XCTAssertEqual(rig.log.count("networkChanged"), 0)
        XCTAssertTrue(rig.log.entries.allSatisfy { !$0.hasPrefix("network(") })
    }

    func testRouteLostDuringInterruptionIsReportedAndUsedOnResume() {
        let rig = Rig(decision: .headset)
        rig.audio.start(micPermission: .granted)
        rig.audio.interruptionBegan()
        rig.log.clear()
        rig.session.decision = .speaker
        rig.audio.routeChanged(reason: .oldDeviceUnavailable)
        XCTAssertEqual(rig.log.entries, ["route(speaker,true)"], "no rebuild while interrupted")
        rig.audio.interruptionEnded(shouldResume: true)
        XCTAssertEqual(rig.log.count("engine.start(speaker)"), 1)
    }

    func testMediaServicesResetRebuildsEverything() {
        let rig = Rig(decision: .headset)
        rig.audio.start(micPermission: .granted)
        rig.log.clear()
        rig.audio.mediaServicesReset()
        XCTAssertEqual(
            rig.log.entries,
            [
                "interrupted(true)", "engine.stop", "session.activate", "engine.start(headset)",
                "session.latency", "interrupted(false)",
            ])
        XCTAssertEqual(rig.audio.status, .running)
    }

    func testFailedStartJoinsListenOnlyWithResume() {
        let rig = Rig()
        rig.session.failActivations = 1
        rig.audio.start(micPermission: .granted)
        XCTAssertEqual(rig.audio.status, .resumeNeeded)
        XCTAssertEqual(rig.log.count("interrupted(true)"), 1)
        rig.audio.resume()
        XCTAssertEqual(rig.audio.status, .running)
        XCTAssertEqual(rig.log.count("interrupted(false)"), 1)
    }

    func testStopDeactivatesAndIgnoresLaterEvents() {
        let rig = Rig()
        rig.audio.start(micPermission: .granted)
        rig.audio.stop()
        XCTAssertEqual(rig.audio.status, .idle)
        XCTAssertEqual(rig.log.count("session.deactivate"), 1)
        rig.log.clear()
        rig.audio.interruptionBegan()
        rig.audio.routeChanged(reason: .oldDeviceUnavailable)
        rig.audio.mediaServicesReset()
        XCTAssertEqual(rig.log.entries, [])
    }

    func testMicLossOnRouteChangeIsReported() {
        let rig = Rig(decision: .headset)
        rig.audio.start(micPermission: .granted)
        rig.log.clear()
        rig.session.inputAvailable = false
        rig.audio.routeChanged(reason: .categoryChange)
        XCTAssertEqual(rig.log.entries.first, "mic(false)")
        rig.audio.routeChanged(reason: .categoryChange)
        XCTAssertEqual(rig.log.count("mic(false)"), 1, "set_mic only when the answer changes")
    }
}
