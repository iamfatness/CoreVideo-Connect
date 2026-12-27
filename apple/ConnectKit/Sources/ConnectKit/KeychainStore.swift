import Foundation
import Security

/// Small secrets in the Keychain (plan decision 11): the app session and guest rejoin credentials.
///
/// Items are generic passwords under service `io.corevideo.connect`, readable after the first
/// unlock (a reconnect with the screen off works), never synchronized, never in a backup that
/// restores to another device (`kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`). On macOS the
/// data protection keychain is used, as on iOS.
public struct KeychainStore: Sendable {
    public static let defaultService = "io.corevideo.connect"

    public enum Failure: Error, Equatable {
        case status(OSStatus)
        case notUTF8
    }

    public let service: String

    public init(service: String = KeychainStore.defaultService) {
        self.service = service
    }

    /// Stores `value` for `account`, replacing any earlier one: an update in place (never a window
    /// with no item, so a credential survives a kill mid-write), or an add when there is none. A
    /// concurrent add of the same account that wins the race is retried as an update.
    public func set(_ value: String, account: String) throws {
        let data = Data(value.utf8)
        var change = itemAttributes
        change[kSecValueData as String] = data
        let st = SecItemUpdate(query(account: account) as CFDictionary, change as CFDictionary)
        if st == errSecSuccess { return }
        guard st == errSecItemNotFound else { throw Failure.status(st) }
        var add = query(account: account)
        add.merge(change) { _, new in new }
        let added = SecItemAdd(add as CFDictionary, nil)
        if added == errSecDuplicateItem {
            let again = SecItemUpdate(query(account: account) as CFDictionary, change as CFDictionary)
            guard again == errSecSuccess else { throw Failure.status(again) }
            return
        }
        guard added == errSecSuccess else { throw Failure.status(added) }
    }

    /// The value for `account`, nil when there is none.
    public func get(account: String) throws -> String? {
        var q = query(account: account)
        q[kSecReturnData as String] = true
        q[kSecMatchLimit as String] = kSecMatchLimitOne
        var out: CFTypeRef?
        let st = SecItemCopyMatching(q as CFDictionary, &out)
        if st == errSecItemNotFound { return nil }
        guard st == errSecSuccess else { throw Failure.status(st) }
        guard let data = out as? Data, let s = String(data: data, encoding: .utf8) else {
            throw Failure.notUTF8
        }
        return s
    }

    /// Removes the value for `account` (no error when there is none).
    public func delete(account: String) throws {
        let st = SecItemDelete(query(account: account) as CFDictionary)
        guard st == errSecSuccess || st == errSecItemNotFound else { throw Failure.status(st) }
    }

    /// What every stored item is written with.
    var itemAttributes: [String: Any] {
        [
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
            kSecAttrSynchronizable as String: false,
        ]
    }

    /// The stored item's attributes as the Keychain reports them (tests).
    func storedAttributes(account: String) throws -> [String: Any]? {
        var q = query(account: account)
        q[kSecReturnAttributes as String] = true
        q[kSecMatchLimit as String] = kSecMatchLimitOne
        var out: CFTypeRef?
        let st = SecItemCopyMatching(q as CFDictionary, &out)
        if st == errSecItemNotFound { return nil }
        guard st == errSecSuccess else { throw Failure.status(st) }
        return out as? [String: Any]
    }

    private func query(account: String) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            // Matches only items that are not synchronized (the only kind written here).
            kSecAttrSynchronizable as String: false,
            kSecUseDataProtectionKeychain as String: true,
        ]
    }
}
