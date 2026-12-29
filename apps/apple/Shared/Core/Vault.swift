import CryptoKit
import Foundation
import LocalAuthentication

/// Everything Bound keeps on this device: keys and secrets in the keychain, the rest in SQLite.
actor Vault {
    struct Opened: Sendable {
        let identity: Identity
        let recoveryKeySaved: Bool
    }

    private let folder: URL
    private let keychain: Keychain
    private var store: BoundStore?

    init() {
        var name = "Bound"
        #if DEBUG
        // Keeps tests, and two copies on one computer, apart from each other.
        if let profile = ProcessInfo.processInfo.environment["BOUND_PROFILE"] { name += "-\(profile)" }
        #endif
        folder = URL.applicationSupportDirectory.appending(path: name)
        keychain = Keychain(service: "us.hauken.\(name.lowercased())")
    }

    /// What this device is set up as, or `nil` if it isn't.
    func open() throws -> Opened? {
        // Without keys, any data came from another device and is of no use to this one.
        guard let keys = try savedKeys() else { return nil }
        let names = try keychain.names()
        let secrets = try names.filter { $0.hasPrefix(Item.secret) }.compactMap { try keychain.read($0) }
        guard let identity = try openStore().identity(keys: keys.publicKeys(), secrets: secrets) else { return nil }
        return Opened(identity: identity, recoveryKeySaved: !names.contains(Item.words))
    }

    /// Creates an identity with this device as its first, and returns its recovery words.
    func create(named name: String, confirmed context: LAContext) throws -> (Opened, words: [String]) {
        try startOver()
        let keys = try OwnKeys.make()
        let new = try newIdentity(keys: keys.publicKeys(), name: name, now: UInt64(Date.now.timeIntervalSince1970))
        let signature = try keys.signChange(new.change.toSign(), confirmed: context)

        // The log comes last. If anything before it fails, this device isn't set up.
        try keychain.save(PropertyListEncoder().encode(keys), as: Item.keys)
        try save(secretOf: new.change)
        try keychain.save(Data(new.recoveryWords.joined(separator: " ").utf8), as: Item.words, presence: true)
        let identity = try new.change.finish(store: openStore(), signature: signature)
        return (Opened(identity: identity, recoveryKeySaved: false), new.recoveryWords)
    }

    /// The recovery words, if the owner hasn't saved them yet.
    func recoveryWords(confirmed context: LAContext) throws -> [String]? {
        try keychain.read(Item.words, context: context).map { String(decoding: $0, as: UTF8.self).components(separatedBy: " ") }
    }

    func forgetRecoveryWords() throws {
        try keychain.delete(Item.words)
    }

    private func save(secretOf change: PendingChange) throws {
        guard let secret = change.newSecret() else { return }
        let name = SHA256.hash(data: secret).prefix(8).map { String(format: "%02x", $0) }.joined()
        try keychain.save(secret, as: Item.secret + name)
    }

    private func savedKeys() throws -> OwnKeys? {
        try keychain.read(Item.keys).map { try PropertyListDecoder().decode(OwnKeys.self, from: $0) }
    }

    /// Clears what an unfinished setup or a deleted app left behind. Never touches a working identity.
    private func startOver() throws {
        guard try open() == nil else { throw BoundError.Changed }
        store = nil
        for name in try keychain.names() { try keychain.delete(name) }
        guard FileManager.default.fileExists(atPath: folder.path) else { return }
        // A log from another device could still help with recovery, so it's kept.
        let old = folder.deletingLastPathComponent().appending(path: "\(folder.lastPathComponent)-before-\(UUID().uuidString)")
        try FileManager.default.moveItem(at: folder, to: old)
        try excludeFromBackup(old)
    }

    private func openStore() throws -> BoundStore {
        if let store { return store }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try excludeFromBackup(folder)
        let opened = try BoundStore.open(path: folder.appending(path: "bound.sqlite").path)
        store = opened
        return opened
    }

    private func excludeFromBackup(_ url: URL) throws {
        var url = url
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try url.setResourceValues(values)
    }

    private enum Item {
        static let keys = "device-keys"
        static let words = "recovery-words"
        static let secret = "owner-secret-"
    }
}
