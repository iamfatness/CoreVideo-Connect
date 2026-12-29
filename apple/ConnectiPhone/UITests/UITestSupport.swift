import UIKit
import XCTest

/// Shared by the panel UI tests: the accessibility audit and the waits.
extension XCTestCase {
    var isPad: Bool { UIDevice.current.userInterfaceIdiom == .pad }

    /// The orientations to check on this device: portrait on an iPhone; both on an iPad.
    var orientations: [UIDeviceOrientation] { isPad ? [.landscapeLeft, .portrait] : [.portrait] }

    /// Runs the audit and returns every issue with the element it names (the handler only takes
    /// over the reporting; any issue fails the caller). No issue type is filtered and no element is
    /// excluded. An audit that did not finish in time (XCTest error -56: the first audit on a cold
    /// simulator, seen on the iPad and on the iPhone) is run again, up to three attempts; one that
    /// still does not finish is itself an issue.
    func audit(_ app: XCUIApplication, settle: TimeInterval = 2) -> [String] {
        // Let the launch settle (first frames, the fixture's join) before the audit walks the tree.
        _ = app.wait(for: .runningForeground, timeout: 10)
        RunLoop.current.run(until: Date().addingTimeInterval(settle))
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

    /// The element's value as text ("" when it has none).
    func text(_ e: XCUIElement) -> String {
        (e.value as? String) ?? ""
    }

    func waitFor(_ e: XCUIElement, value: String, timeout: TimeInterval = 5) -> Bool {
        wait(e, NSPredicate(format: "value == %@", value), timeout)
    }

    func waitNot(_ e: XCUIElement, value: String, timeout: TimeInterval = 5) -> Bool {
        wait(e, NSPredicate(format: "NOT (value == %@)", value), timeout)
    }

    func waitFor(_ e: XCUIElement, valueContains s: String, timeout: TimeInterval = 5) -> Bool {
        wait(e, NSPredicate(format: "value CONTAINS %@", s), timeout)
    }

    func waitFor(_ e: XCUIElement, valueLacks s: String, timeout: TimeInterval = 5) -> Bool {
        wait(e, NSPredicate(format: "NOT (value CONTAINS %@)", s), timeout)
    }

    func waitFor(_ e: XCUIElement, selected: Bool, timeout: TimeInterval = 5) -> Bool {
        wait(e, NSPredicate(format: "isSelected == %@", NSNumber(value: selected)), timeout)
    }

    func waitGone(_ e: XCUIElement, timeout: TimeInterval = 5) -> Bool {
        wait(e, NSPredicate(format: "exists == false"), timeout)
    }

    private func wait(_ e: XCUIElement, _ p: NSPredicate, _ timeout: TimeInterval) -> Bool {
        XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: p, object: e)], timeout: timeout) == .completed
    }
}
