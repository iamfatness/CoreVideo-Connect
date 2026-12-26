import Security
import XCTest

@testable import ConnectKit

final class KeychainStoreTests: XCTestCase {
    /// What every item is written with, whether or not this host can reach the keychain.
    func testItemAttributes() {
        let a = KeychainStore().itemAttributes
        XCTAssertEqual(KeychainStore().service, "io.corevideo.connect")
        XCTAssertEqual(
            a[kSecAttrAccessible as String] as? String,
            kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String)
        XCTAssertEqual(a[kSecAttrSynchronizable as String] as? Bool, false)
    }

    func testRoundTripAndAccessibility() throws {
        let store = KeychainStore()
        let account = "test-\(UUID().uuidString)"
        do {
            try store.set("first", account: account)
        } catch KeychainStore.Failure.status(errSecMissingEntitlement) {
            // The data protection keychain needs a signed host with an application identifier
            // (keychain-access-groups); an unsigned `swift test` runner on macOS has none. The app's
            // simulator tests (signed for the simulator) run this round trip.
            throw XCTSkip("data protection keychain unavailable to an unsigned test host (errSecMissingEntitlement)")
        }
        defer { try? store.delete(account: account) }

        XCTAssertEqual(try store.get(account: account), "first")
        try store.set("second", account: account)
        XCTAssertEqual(try store.get(account: account), "second")

        let attrs = try XCTUnwrap(try store.storedAttributes(account: account))
        XCTAssertEqual(
            attrs[kSecAttrAccessible as String] as? String,
            kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String)
        let sync = (attrs[kSecAttrSynchronizable as String] as? NSNumber)?.boolValue ?? false
        XCTAssertFalse(sync)

        try store.delete(account: account)
        XCTAssertNil(try store.get(account: account))
        XCTAssertNil(try store.storedAttributes(account: account))
        try store.delete(account: account)  // deleting nothing is not an error
    }
}
