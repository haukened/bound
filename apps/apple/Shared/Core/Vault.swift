import Foundation
import LocalAuthentication

/// Everything Bound keeps on this device: keys and secrets in the keychain, the rest in SQLite.
actor Vault: NearbyStorage {
    struct Opened: Sendable {
        let identity: Identity
        let recoveryKeySaved: Bool
    }

    private let folder: URL
    private let keychain: Keychain
    private var store: BoundStore?
    /// This device's keys while it joins an identity. They're saved once it has.
    private var joiningKeys: OwnKeys?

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
        let secrets = try names.filter { $0.hasPrefix(Item.secret) }.sorted().compactMap { try keychain.read($0) }
        guard let identity = try openStore().identity(keys: keys.publicKeys(), secrets: secrets) else { return nil }
        return Opened(identity: identity, recoveryKeySaved: !names.contains(Item.words(identity.recoveryKeyId())))
    }

    /// Creates an identity with this device as its first, and returns its recovery words.
    func create(named name: String, confirmed context: LAContext) throws -> (Opened, words: [String]) {
        try startOver()
        let keys = try OwnKeys.make()
        let new = try newIdentity(keys: keys.publicKeys(), name: name, now: UInt64(Date.now.timeIntervalSince1970))
        let signature = try keys.signChange(new.change.toSign(), confirmed: context)

        // The log comes last. If anything before it fails, this device isn't set up.
        try keychain.save(PropertyListEncoder().encode(keys), as: Item.keys)
        try new.change.newSecret().map(save)
        try keep(new)
        let identity = try new.change.finish(store: openStore(), signature: signature)
        return (Opened(identity: identity, recoveryKeySaved: false), new.words)
    }

    /// Replaces the recovery key, given its current words, and returns the new ones.
    func replaceRecoveryKey(_ words: String, confirmed context: LAContext) throws -> (Opened, words: [String]) {
        let (keys, identity) = try current()
        let new = try identity.replaceRecoveryKey(words: words, now: UInt64(Date.now.timeIntervalSince1970))
        let signature = try keys.signChange(new.change.toSign(), confirmed: context)
        try keep(new)
        let replaced = try new.change.finish(store: openStore(), signature: signature)
        return (Opened(identity: replaced, recoveryKeySaved: false), new.words)
    }

    /// The recovery words, if the owner hasn't saved them yet.
    func recoveryWords(confirmed context: LAContext) throws -> [String]? {
        try keychain.read(Item.words(current().identity.recoveryKeyId()), context: context).map { String(decoding: $0, as: UTF8.self).components(separatedBy: " ") }
    }

    func forgetRecoveryWords() throws {
        for name in try keychain.names() where name.hasPrefix(Item.words) { try keychain.delete(name) }
    }

    /// Makes keys for a device that's about to join an identity.
    func prepareToJoin() throws -> DeviceKeys {
        try startOver()
        let keys = try OwnKeys.make()
        joiningKeys = keys
        return try keys.publicKeys()
    }

    func signChange(_ bytes: Data, confirmed context: LAContext) throws -> Data {
        guard let keys = try joiningKeys ?? savedKeys() else { throw BoundError.Unavailable }
        return try keys.signChange(bytes, confirmed: context)
    }

    /// Removes one of the owner's other devices, and replaces the secret it knew.
    func remove(_ device: DeviceInfo, confirmed context: LAContext) throws -> Opened {
        let (keys, identity) = try current()
        let change = try identity.removeDevice(device: device.id, now: UInt64(Date.now.timeIntervalSince1970))
        let signature = try keys.signChange(change.toSign(), confirmed: context)
        try change.newSecret().map(save)
        let removed = try change.finish(store: openStore(), signature: signature)
        return try Opened(identity: removed, recoveryKeySaved: !keychain.names().contains(Item.words(removed.recoveryKeyId())))
    }

    func signer() throws -> OwnSigner {
        try OwnSigner(current().keys)
    }

    /// Saves what another device knew and this one didn't.
    func save(_ connection: NearbyConnection, secrets: [SealedOwnerSecret]) throws -> [NearbyStep] {
        guard let keys = try savedKeys() else { throw BoundError.Unavailable }
        for secret in secrets { try save(keys.open(secret)) }
        return try connection.save(store: openStore())
    }

    func noteContact(on connection: NearbyConnection) throws {
        try connection.noteContact(store: openStore(), now: UInt64(Date.now.timeIntervalSince1970))
    }

    func noteConflict(on connection: NearbyConnection) throws {
        try connection.noteConflict(store: openStore())
    }

    func sayPrekeysLeft(on connection: NearbyConnection) throws -> [NearbyStep] {
        try connection.sayPrekeysLeft(store: openStore())
    }

    /// Saves the private halves first, so that nothing arrives that can't be opened.
    func sendPrekeys(_ secrets: [NewPrekeySecrets], on connection: NearbyConnection) throws -> [NearbyStep] {
        for batch in secrets { try keychain.save(batch.keys, as: Item.prekeys(batch)) }
        return connection.sendPrekeys()
    }

    func keepPrekeys(from connection: NearbyConnection) throws {
        try connection.keepPrekeys(store: openStore())
    }

    /// Chooses which version of the device list to keep, given the recovery words.
    func settle(keepingThis: Bool, words: String) throws -> Opened {
        let (keys, identity) = try current()
        let settlement = try identity.settle(keepThis: keepingThis, words: words)
        for secret in settlement.sealedSecrets() { try save(keys.open(secret)) }
        try settlement.finish(store: openStore())
        guard let opened = try open() else { throw BoundError.Damaged }
        return opened
    }

    /// Forgets the identity this device is in, so that it can be set up again.
    func leave() throws {
        try startOver(leaving: true)
    }

    /// Saves what both devices agreed on, and returns what to do next.
    func finish(_ pairing: Pairing, saving secrets: [NewSecret]) throws -> [PairingStep] {
        // As in setup, the log comes last.
        if let joiningKeys { try keychain.save(PropertyListEncoder().encode(joiningKeys), as: Item.keys) }
        for secret in secrets { try save(secret) }
        let steps = try pairing.save(store: openStore())
        joiningKeys = nil
        return steps
    }

    private func current() throws -> (keys: OwnKeys, identity: Identity) {
        guard let keys = try savedKeys(), let identity = try open()?.identity else { throw BoundError.Unavailable }
        return (keys, identity)
    }

    /// Keeps the words until the owner has saved them.
    private func keep(_ new: NewRecoveryKey) throws {
        try keychain.save(Data(new.words.joined(separator: " ").utf8), as: Item.words(new.keyId), presence: true)
    }

    private func save(_ secret: NewSecret) throws {
        // Zeros keep the names in order.
        try keychain.save(secret.bytes, as: Item.secret + String(format: "%08d", secret.number))
    }

    private func savedKeys() throws -> OwnKeys? {
        try keychain.read(Item.keys).map { try PropertyListDecoder().decode(OwnKeys.self, from: $0) }
    }

    /// Clears what an unfinished setup or a deleted app left behind, or an identity this device was
    /// removed from. Touches a working one only when `leaving` it.
    private func startOver(leaving: Bool = false) throws {
        if !leaving, let opened = try open(), !opened.identity.isRemoved() { throw BoundError.Changed }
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
        static let words = "recovery-words-"
        /// Words from a change that never finished have another ID, so they're never shown.
        static func words(_ keyID: String) -> String { words + keyID }
        static let secret = "owner-secret-"
        /// Who may send with them, when they were made, and which kind they are. Two batches can be
        /// made in the same second, so each name ends differently.
        static func prekeys(_ batch: NewPrekeySecrets) -> String {
            let sender = batch.sender.map { String(format: "%02x", $0) }.joined()
            return "prekeys-\(sender)-\(batch.time)-\(batch.isFallback ? "fallback" : "once")-\(UUID().uuidString)"
        }
    }
}
