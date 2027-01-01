import Foundation
import LocalAuthentication
import Security

private let log = Log("keychain")

/// Bound's items in the keychain. They never leave this device or enter a backup.
struct Keychain: Sendable {
    enum Failure: Error {
        /// The device hasn't been unlocked since it started.
        case locked
        /// The owner didn't confirm that it's them.
        case notConfirmed
        case other(OSStatus)
    }

    let service: String
    private static let protected = "Needs the owner"

    /// Adds or replaces an item. With `presence`, reading it needs Face ID, Touch ID or the passcode.
    func save(_ data: Data, as name: String, presence: Bool = false) throws {
        var item = query(name)
        SecItemDelete(item as CFDictionary)
        item[kSecValueData] = data
        if presence, usesDataProtection {
            let access = SecAccessControlCreateWithFlags(nil, kSecAttrAccessibleWhenUnlockedThisDeviceOnly, .userPresence, nil)
            guard let access else { throw Failure.other(errSecParam) }
            item[kSecAttrAccessControl] = access
            item[kSecAttrLabel] = Self.protected
        } else {
            item[kSecAttrAccessible] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        }
        try check(SecItemAdd(item as CFDictionary, nil))
    }

    /// Replaces the content of an item in one step, so that it's never missing.
    func update(_ data: Data, as name: String) throws {
        try check(SecItemUpdate(query(name) as CFDictionary, [kSecValueData: data] as CFDictionary))
    }

    /// The item, or `nil` if there is none.
    func read(_ name: String, context: LAContext? = nil) throws -> Data? {
        var item = query(name)
        item[kSecReturnData] = true
        if let context { item[kSecUseAuthenticationContext] = context }
        var result: CFTypeRef?
        let status = SecItemCopyMatching(item as CFDictionary, &result)
        if status == errSecItemNotFound { return nil }
        try check(status)
        return result as? Data
    }

    /// The names of all items, except those that need the owner's presence. On a Mac, merely listing
    /// one of those would ask for it.
    func names() throws -> [String] {
        var item = query(nil)
        if usesDataProtection { item[kSecUseAuthenticationUI] = kSecUseAuthenticationUISkip }
        item[kSecReturnAttributes] = true
        item[kSecMatchLimit] = kSecMatchLimitAll
        var result: CFTypeRef?
        let status = SecItemCopyMatching(item as CFDictionary, &result)
        if status == errSecItemNotFound { return [] }
        try check(status)
        return (result as? [[CFString: Any]] ?? []).compactMap { $0[kSecAttrAccount] as? String }
    }

    /// Whether there's such an item, even one that needs the owner's presence. Never asks for it.
    func has(_ name: String) throws -> Bool {
        var item = query(name)
        let context = LAContext()
        context.interactionNotAllowed = true
        item[kSecUseAuthenticationContext] = context
        let status = SecItemCopyMatching(item as CFDictionary, nil)
        if status == errSecItemNotFound { return false }
        // It's there, but needs the owner.
        if status != errSecInteractionNotAllowed { try check(status) }
        return true
    }

    /// Deletes every item, or only those that need the owner's presence. Never asks for it.
    func deleteAll(protectedOnly: Bool = false) throws {
        var item = query(nil)
        if protectedOnly { item[kSecAttrLabel] = Self.protected }
        // The login keychain deletes one at a time, and can say that there are none while something else changes
        // it. So it has to say so a few times in a row, with more and more time in between.
        var empty = 0
        for _ in 0..<100 {
            var status = errSecSuccess
            while status == errSecSuccess { status = SecItemDelete(item as CFDictionary) }
            if status != errSecItemNotFound { try check(status) }
            if !protectedOnly, try !names().isEmpty {
                if empty > 0 { log.notice("The keychain wasn't empty after all", .number(empty)) }
                empty = 0
                continue
            }
            empty += 1
            if usesDataProtection || empty == 5 { return }
            // A busy Mac takes longer. Only builds for tests get here.
            usleep(20_000 << empty)
        }
        throw Failure.other(errSecDuplicateItem)
    }

    func delete(_ name: String) throws {
        let status = SecItemDelete(query(name) as CFDictionary)
        if status != errSecItemNotFound { try check(status) }
    }

    private func query(_ name: String?) -> [CFString: Any] {
        var query: [CFString: Any] = [
            kSecClass: kSecClassGenericPassword,
            kSecAttrService: service,
            kSecUseDataProtectionKeychain: usesDataProtection,
        ]
        query[kSecAttrAccount] = name
        return query
    }

    private func check(_ status: OSStatus) throws {
        switch status {
        case errSecSuccess: return
        case errSecInteractionNotAllowed: throw Failure.locked
        case errSecUserCanceled, errSecAuthFailed: throw Failure.notConfirmed
        default: throw Failure.other(status)
        }
    }
}

/// A Mac app without a signing team can't use the device-only keychain, so such debug builds use
/// the login keychain instead. Release builds never do: there, saving fails.
private let usesDataProtection: Bool = {
    #if DEBUG && os(macOS)
    // Only adding an item shows whether that's allowed. Looking for one just finds nothing.
    let probe: [CFString: Any] = [
        kSecClass: kSecClassGenericPassword,
        kSecAttrService: "us.hauken.bound.probe",
        kSecAttrAccount: "probe",
        kSecValueData: Data(),
        kSecUseDataProtectionKeychain: true,
    ]
    return SecItemAdd(probe as CFDictionary, nil) != errSecMissingEntitlement
    #else
    return true
    #endif
}()
