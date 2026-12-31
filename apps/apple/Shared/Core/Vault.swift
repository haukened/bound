import CryptoKit
import Foundation
import LocalAuthentication

private let log = Log("storage")

/// How far deleting the owner's identity has come. It's kept, in case Bound is stopped meanwhile.
enum DeletionMark: String {
    /// The owner said yes. Some relays may have deleted it, and here everything is still there.
    case asked
    /// Every relay that could has deleted it, or the owner doesn't want to wait for them.
    case erasing

    static let key = "deletion" + (profile.map { "-\($0)" } ?? "")
    static var now: Self? {
        get { Lifetime.settings?.string(forKey: key).flatMap(Self.init) }
        set { Lifetime.settings?.set(newValue?.rawValue, forKey: key) }
    }
}

/// Whether this device was set up with keys that Bound no longer uses, and has to be set up again. The first
/// screen says so until it is.
enum FreshStart {
    static let key = "freshStart" + (profile.map { "-\($0)" } ?? "")
    static var isNeeded: Bool {
        get { Lifetime.settings?.bool(forKey: key) ?? false }
        set { if newValue { Lifetime.settings?.set(true, forKey: key) } else { Lifetime.settings?.removeObject(forKey: key) } }
    }
}

/// Everything Bound keeps on this device: keys and secrets in the keychain, the rest in SQLite.
actor Vault: NearbyStorage, RelayStorage {
    struct Opened: Sendable {
        let identity: Identity
        let recoveryKeySaved: Bool
    }

    private let folder: URL
    private let keychain: Keychain
    private var store: BoundStore?
    private var openTransfers: Transfers?
    private let inbox: any Inbox
    /// This device's keys while it joins an identity. They're saved once it has.
    private var joiningKeys: OwnKeys?

    init(inbox: any Inbox) {
        self.inbox = inbox
        let name = "Bound" + (profile.map { "-\($0)" } ?? "")
        #if os(iOS)
        // The share sheet and notifications use the same data.
        let place = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: appGroup) ?? .applicationSupportDirectory
        #else
        let place = URL.applicationSupportDirectory
        #endif
        folder = place.appending(path: name)
        DebugLog.keep(in: place.appending(path: "\(name) log"))
        keychain = Keychain(service: "us.hauken.\(name.lowercased())")
    }

    /// What this device is set up as, or `nil` if it isn't.
    func open() throws -> Opened? {
        if DeletionMark.now == .erasing {
            // Bound was stopped halfway. Only the app itself goes on with it.
            guard inbox.looksAfterKeys else { return nil }
            try erase()
        }
        // Nothing made with the keys from before 0.5.0 works with any device now. Saved files stay.
        if inbox.looksAfterKeys, try keychain.has(Item.oldKeys) {
            if try keychain.has(Item.keys) {
                // An older Bound was opened again meanwhile. What's set up now stays, and opens even if this fails.
                // Then the next time does it.
                try? keychain.delete(Item.oldKeys)
            } else {
                log.notice("Has to be set up again")
                FreshStart.isNeeded = true
                DeletionMark.now = nil
                try clear()
            }
        }
        // Without keys, any data came from another device and is of no use to this one.
        guard let keys = try savedKeys() else { return nil }
        let secrets = try keychain.names().filter { $0.hasPrefix(Item.secret) }.sorted().compactMap { try keychain.read($0) }
        guard let identity = try openStore().identity(keys: keys.publicKeys(), secrets: secrets) else { return nil }
        if FreshStart.isNeeded { FreshStart.isNeeded = false }
        return try Opened(identity: identity, recoveryKeySaved: !keychain.has(Item.words(identity.recoveryKeyId())))
    }

    /// Creates an identity with this device as its first, and returns its recovery words.
    func create(named name: String, confirmed context: LAContext) throws -> (Opened, words: [String]) {
        try startOver()
        let keys = try OwnKeys.make()
        let new = try newIdentity(
            keys: keys.publicKeys(), name: name, now: UInt64(Date.now.timeIntervalSince1970), signer: OwnSigner(keys)
        )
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
        try keychain.delete(Item.words(current().identity.recoveryKeyId()))
        // Also those from a change that never finished.
        try keychain.deleteAll(protectedOnly: true)
    }

    /// Adds this device to an identity that the recovery key found, and removes the devices that are
    /// lost. Also returns whether any couldn't be removed.
    func rejoin(_ found: FoundIdentity, named name: String, removing lost: [Data], confirmed context: LAContext) throws -> (Opened, hasFailed: Bool) {
        try startOver()
        let keys = try OwnKeys.make()
        let new = try found.join(
            keys: keys.publicKeys(), name: name, now: UInt64(Date.now.timeIntervalSince1970), signer: OwnSigner(keys)
        )
        let signature = try keys.signChange(new.change.toSign(), confirmed: context)

        // As with a new identity, the log comes last.
        try keychain.save(PropertyListEncoder().encode(keys), as: Item.keys)
        for secret in new.secrets { try save(secret) }
        var opened = Opened(identity: try new.change.finish(store: openStore(), signature: signature), recoveryKeySaved: true)
        var hasFailed = false
        for device in lost {
            do {
                opened = try remove(device, confirmed: context)
            } catch {
                log.error("Not removed", .error(error))
                hasFailed = true
            }
        }
        return (opened, hasFailed)
    }

    /// Makes keys for a device that's about to join an identity.
    func prepareToJoin(named name: String) throws -> PairingParty {
        try startOver()
        let keys = try OwnKeys.make()
        joiningKeys = keys
        return try PairingParty.newDevice(keys: keys.publicKeys(), name: name, signer: OwnSigner(keys))
    }

    func signChange(_ bytes: Data, confirmed context: LAContext) throws -> Data {
        guard let keys = try joiningKeys ?? savedKeys() else { throw BoundError.Unavailable }
        return try keys.signChange(bytes, confirmed: context)
    }

    /// Removes one of the owner's other devices, and replaces the secret it knew.
    func remove(_ device: Data, confirmed context: LAContext) throws -> Opened {
        let opened = try change(confirmed: context) { try $0.removeDevice(device: device, now: $1) }
        keepPeople(confirmed: context)
        return opened
    }

    /// Changes what one of the owner's other devices may do.
    func limit(_ device: Data, to rules: DeviceRules, confirmed context: LAContext) throws -> Opened {
        let opened = try change(confirmed: context) { try $0.setRules(device: device, rules: rules, now: $1) }
        keepPeople(confirmed: context)
        return opened
    }

    /// Whoever that device had added stays, since the owner is confirming anyway.
    private func keepPeople(confirmed context: LAContext) {
        do { try approvePeople(confirmed: context) } catch {
            // The list of people offers it again.
            log.error("People not approved", .error(error))
        }
    }

    /// Confirms everybody who was added by a device that's removed or has a limit now.
    func approvePeople(confirmed context: LAContext) throws {
        let (keys, identity) = try current()
        guard let pending = try identity.approvePeople(store: openStore(), signer: OwnSigner(keys)) else { return }
        try pending.finish(store: openStore(), signatures: pending.toSign().map { try keys.signChange($0, confirmed: context) })
    }

    /// Whether anybody waits for that. A device with limits can't do it.
    func needsApproval() throws -> Bool {
        try withPeople { try $0.canChangeDevices() && $0.approvePeople(store: $1, signer: $2) != nil }
    }

    /// Reads or changes the list of people, with the identity as it's saved now.
    func withPeople<Result: Sendable>(_ act: @Sendable (Identity, BoundStore, OwnSigner) throws -> Result) throws -> Result {
        let (keys, identity) = try current()
        return try act(identity, openStore(), OwnSigner(keys))
    }

    func exchangePeople(on connection: NearbyConnection) throws -> [NearbyStep] {
        try connection.exchangePeople(store: openStore(), identity: current().identity)
    }

    /// Tells all the owner's devices to use a relay that already let the owner in.
    func useRelay(_ code: RelayCode, confirmed context: LAContext) throws -> Opened {
        try change(confirmed: context) { try code.useRelay(identity: $0, now: $1) }
    }

    /// Tells all the owner's devices to stop using the relay.
    func stopUsingRelay(confirmed context: LAContext) throws -> Opened {
        try change(confirmed: context) { try $0.stopUsingRelay(now: $1) }
    }

    /// Makes a change to the owner's devices, given the identity and the time.
    private func change(confirmed context: LAContext, _ make: (Identity, UInt64) throws -> PendingChange) throws -> Opened {
        let (keys, identity) = try current()
        let change = try make(identity, UInt64(Date.now.timeIntervalSince1970))
        let signature = try keys.signChange(change.toSign(), confirmed: context)
        try change.newSecret().map(save)
        let changed = try change.finish(store: openStore(), signature: signature)
        return try Opened(identity: changed, recoveryKeySaved: !keychain.has(Item.words(changed.recoveryKeyId())))
    }

    func identity() throws -> Identity { try current().identity }

    func signer() throws -> OwnSigner {
        try OwnSigner(current().keys)
    }

    /// Opens and saves owner secrets from the device list. A thief can remove a device with rubbish in
    /// place of a secret. The list must still be followed, or this device would never hear that the
    /// thief was removed. So something random takes the secret's place until the next removal.
    private func save(_ secrets: [SealedOwnerSecret], with keys: OwnKeys) throws {
        for secret in secrets {
            try save(keys.open(secret) ?? NewSecret(number: secret.number, bytes: SymmetricKey(size: .bits256).withUnsafeBytes { Data($0) }))
        }
    }

    /// Saves what another device knew and this one didn't.
    func save(_ connection: NearbyConnection, secrets: [SealedOwnerSecret]) throws -> [NearbyStep] {
        guard let keys = try savedKeys() else { throw BoundError.Unavailable }
        try save(secrets, with: keys)
        return try connection.save(store: openStore())
    }

    /// Saves what the relay knew and this device didn't.
    func save(_ connection: RelayConnection, secrets: [SealedOwnerSecret]) throws {
        guard let keys = try savedKeys() else { throw BoundError.Unavailable }
        try save(secrets, with: keys)
        try connection.save(store: openStore())
    }

    func noteConflict(on connection: RelayConnection) throws {
        try connection.noteConflict(store: openStore())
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
        try save(secrets) ? connection.sendPrekeys() : []
    }

    func publishPrekeys(_ secrets: [NewPrekeySecrets], on connection: RelayConnection) throws -> [RelayStep] {
        // The relay says how many are left, and it could lie. There's always room for devices nearby.
        try save(secrets, most: Self.mostBatches - 20) ? connection.publishPrekeys() : []
    }

    private func save(_ secrets: [NewPrekeySecrets], most: Int = mostBatches) throws -> Bool {
        guard try savedKeys() != nil else { throw BoundError.Unavailable }
        for batch in secrets {
            // Far more than any device needs. One that keeps asking gets no more.
            guard try keychain.names().filter({ $0.hasPrefix(Item.prekeys(from: batch.sender)) }).count < most else { return false }
            try keychain.save(batch.keys, as: Item.prekeys(batch))
        }
        return true
    }

    func keepPrekeys(from connection: NearbyConnection) throws {
        try connection.keepPrekeys(store: openStore())
    }

    func openFileKey(_ key: SealedFileKey, on connection: NearbyConnection) throws -> [NearbyStep] {
        // The share sheet leaves it to the app.
        guard inbox.canReceive else { return [] }
        return try connection.fileKeyOpened(transfer: key.transfer, opened: open(key), saveAutomatically: inbox.savesAutomatically)
    }

    func openFileKey(_ key: SealedFileKey, on connection: RelayConnection) async throws -> [RelayStep] {
        guard inbox.canReceive else { return [] }
        let (opened, isWanted) = try (open(key), inbox.savesAutomatically)
        // This can put together a large file. The vault does other things meanwhile.
        return try await Task.detached { try connection.fileKeyOpened(transfer: key.transfer, opened: opened, saveAutomatically: isWanted) }.value
    }

    /// Returns nothing if the prekey is gone. Throws if the hardware refuses, as it may be locked, and
    /// the file must wait.
    private func open(_ key: SealedFileKey) throws -> OpenedFileKey? {
        let (keys, _) = try current()
        // The core has the prekeys for people.
        if key.isFromPerson { return OpenedFileKey(inner: try keys.open(key), prekey: Data()) }
        for name in try keychain.names() where name.hasPrefix(Item.prekeys(from: key.sender)) {
            guard let batch = try keychain.read(name), let place = findPrekey(keys: batch, prekey: key.prekey) else { continue }
            return OpenedFileKey(inner: try keys.open(key), prekey: Self.key(place, of: batch))
        }
        return nil
    }

    func openNoteKey(_ keys: [SealedNoteKey], context: Data, on connection: RelayConnection) throws -> [RelayStep] {
        try connection.noteKeyOpened(key: current().keys.open(keys, context: context))
    }

    /// What's known of a file from another device.
    private func received(_ transfer: Data) throws -> TransferInfo? {
        let all = try transfers().list(identity: current().identity, now: UInt64(Date.now.timeIntervalSince1970))
        return all.first { !$0.isSending && $0.id == transfer }
    }

    // Saving can take a while, and even wait for the owner. The vault does other things meanwhile. The
    // connection keeps the file to itself until it hears the result.
    func place(_ file: ArrivedFile, on connection: NearbyConnection) async throws -> [NearbyStep] { try await connection.placed(result: place(file)) }
    func place(_ file: ArrivedFile, on connection: RelayConnection) async -> [RelayStep] { await connection.placed(result: place(file)) }

    private func place(_ file: ArrivedFile) async -> PlaceResult {
        do {
            var file = file
            if let known = try received(file.transfer) {
                (file.mediaType, file.isFolder) = (known.mediaType, known.isFolder)
                if known.isFolder { file.name = known.name }
            }
            do { try await inbox.place(file) } catch BoundError.Damaged where file.isFolder { return .damaged }
            return .done
        } catch {
            log.error("Not saved", .error(error))
            let isFull = error as? BoundError == .DiskFull || (error as? CocoaError)?.code == .fileWriteOutOfSpace
            return isFull ? .diskFull : .unavailable
        }
    }

    /// Destroys the private halves of prekeys that have done their work, so that nobody who gets
    /// into this device later can open those files again.
    func destroySpentPrekeys(alsoFallbacks: Bool) throws {
        // The share sheet opens no files, so it can't tell which keys are still needed.
        guard inbox.looksAfterKeys else { return }
        let transfers = try transfers()
        for spent in try transfers.spentPrekeys(identity: current().identity) {
            for name in try keychain.names() where name.hasPrefix(Item.prekeys(from: spent.sender)) && !name.contains(Item.fallback) {
                guard var batch = try keychain.read(name), let place = findPrekey(keys: batch, prekey: spent.prekey) else { continue }
                batch.removeSubrange(Self.range(of: place, in: batch))
                if batch.isEmpty { try keychain.delete(name) } else { try keychain.update(batch, as: name) }
            }
            try transfers.prekeyDestroyed(transfer: spent.transfer)
        }
        try destroyOldPrekeys(alsoFallbacks: alsoFallbacks)
    }

    /// Destroys prekeys of devices that were removed, and fallbacks that were replaced so long ago
    /// that nothing sent with them can still be on its way. A device that was off for long must first
    /// see what waits for it.
    private func destroyOldPrekeys(alsoFallbacks: Bool) throws {
        let identity = try current().identity
        // Settling a conflict can bring a device back.
        guard identity.conflict() == nil else { return }
        let devices = identity.devices().map { Item.prekeys(from: $0.id) }
        let now = UInt64(Date.now.timeIntervalSince1970)
        let names = try keychain.names().filter { $0.hasPrefix(Item.prekeys) }
        for name in names where !devices.contains(where: name.hasPrefix) { try keychain.delete(name) }
        for device in devices where alsoFallbacks {
            let fallbacks = names.filter { $0.hasPrefix(device) && $0.contains(Item.fallback) }
                .compactMap { name in Item.time(of: name, from: device).map { (name: name, time: $0) } }
                .sorted { $0.time < $1.time }
            // One for a file that never came, perhaps because a relay kept it, must not last forever.
            for name in names where name.hasPrefix(device) && !name.contains(Item.fallback) {
                if let time = Item.time(of: name, from: device), time + Self.longestBatch < now { try keychain.delete(name) }
            }
            for (old, new) in zip(fallbacks, fallbacks.dropFirst()) where new.time + Self.longestTransfer < now { try keychain.delete(old.name) }
        }
    }

    private static let mostBatches = 50
    /// Other devices use a one-time prekey for 30 days, and what they send lasts for 30 more. The rest
    /// is for clocks that differ.
    private static let longestBatch: UInt64 = 90 * 24 * 60 * 60
    /// 30 days, in seconds.
    private static let longestTransfer: UInt64 = 30 * 24 * 60 * 60

    private static func range(of place: UInt32, in batch: Data) -> Range<Data.Index> {
        let start = batch.startIndex + Int(place) * 32
        return start..<start + 32
    }

    private static func key(_ place: UInt32, of batch: Data) -> Data { Data(batch[range(of: place, in: batch)]) }

    /// Chooses which version of the device list to keep, given the recovery words.
    func settle(keepingThis: Bool, words: String) throws -> Opened {
        let (keys, identity) = try current()
        let settlement = try identity.settle(keepThis: keepingThis, words: words)
        try save(settlement.sealedSecrets(), with: keys)
        try settlement.finish(store: openStore())
        guard let opened = try open() else { throw BoundError.Damaged }
        return opened
    }

    /// Forgets the identity this device is in, so that it can be set up again.
    func leave() throws { try clear() }

    struct RelayLeft: Equatable {
        let name: String
        let why: NotDeleted
    }

    /// Deletes the identity at every relay that may have it, and returns those where it may still be.
    func deleteAtRelays(confirmed context: LAContext) async throws -> [RelayLeft] {
        let (keys, identity) = try current()
        var left: [RelayLeft] = []
        for relay in identity.deletions(signer: OwnSigner(keys)) {
            var step = relay.start()
            while step != .gone {
                switch step {
                case .ask(let request):
                    let answer = try? await RelayWeb.shared.send(request)
                    step = relay.answered(status: answer?.status, body: answer?.body ?? Data())
                case .confirm(let bytes): step = try relay.confirmed(signature: keys.signChange(bytes, confirmed: context))
                case .failed(let why):
                    log.notice("Not deleted at a relay", .state(why))
                    left.append(RelayLeft(name: relay.name(), why: why))
                    step = .gone
                case .gone: break
                }
            }
        }
        return left
    }

    /// Deletes everything about the owner on this device, but not the files that were saved.
    func erase() throws {
        DeletionMark.now = .erasing
        try clear()
        DebugLog.forget()
        Self.forgetSettings()
        DeletionMark.now = nil
    }

    private static func forgetSettings() {
        let suffix = profile.map { "-\($0)" } ?? ""
        #if os(iOS)
        // The marks that notifications have are random too, and iOS knows them.
        let kept = [DeletionMark.key, SystemUploads.namesKey, "notice-mark" + suffix, "test"]
        let shared = UserDefaults(suiteName: appGroup)
        for key in shared?.dictionaryRepresentation().keys.map(\.self) ?? [] where key.contains(suffix) || suffix.isEmpty {
            if !kept.contains(key) { shared?.removeObject(forKey: key) }
        }
        UserDefaults.standard.removeObject(forKey: "cleared" + suffix)
        #else
        // macOS and the updater keep theirs in the same place.
        let own = [
            FolderInbox.Setting.folder, FolderInbox.Setting.savesAutomatically, FolderInbox.Setting.isChosen, FolderInbox.Setting.saved,
            Lifetime.setting, ShownToPeople.setting, Notices.setting, farewellsKey,
        ]
        for key in own { FolderInbox.settings.removeObject(forKey: key) }
        #endif
        UserDefaults.standard.removeObject(forKey: "seenDevices" + suffix)
    }

    /// Saves what both devices agreed on, and returns what to do next.
    func finish(_ pairing: Pairing, saving secrets: [NewSecret]) throws -> [PairingStep] {
        // As in setup, the log comes last.
        if let joiningKeys { try keychain.save(PropertyListEncoder().encode(joiningKeys), as: Item.keys) }
        guard try savedKeys() != nil else { throw BoundError.Unavailable }
        for secret in secrets { try save(secret) }
        let steps = try pairing.save(store: openStore())
        joiningKeys = nil
        return steps
    }

    @MainActor func farewells() -> [String: Date] { Lifetime.settings?.dictionary(forKey: Self.farewellsKey) as? [String: Date] ?? [:] }
    @MainActor func keepFarewells(_ farewells: [String: Date]) { Lifetime.settings?.set(farewells, forKey: Self.farewellsKey) }
    /// The share sheet can say them too.
    private static let farewellsKey = "farewells" + (profile.map { "-\($0)" } ?? "")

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
    /// removed from. Never touches a working one.
    private func startOver() throws {
        if let opened = try open(), !opened.identity.isRemoved() { throw BoundError.Changed }
        try clear()
    }

    /// Deletes the keys, then everything else that's kept for an identity, but not the files that were saved.
    private func clear() throws {
        inbox.forgetPlaces()
        (store, openTransfers, joiningKeys) = (nil, nil, nil)
        try keychain.deleteAll()
        let (files, place, old) = (FileManager.default, folder.deletingLastPathComponent(), "\(folder.lastPathComponent)-before-")
        // Something may still write to it. Under another name, nothing new gets in.
        if files.fileExists(atPath: folder.path) { try files.moveItem(at: folder, to: place.appending(path: old + UUID().uuidString)) }
        // Bound used to keep these.
        guard files.fileExists(atPath: place.path) else { return }
        for name in try files.contentsOfDirectory(atPath: place.path) where name.hasPrefix(old) { try files.removeItem(at: place.appending(path: name)) }
    }

    /// Every file on its way to or from this device.
    func transfers() throws -> Transfers {
        if let openTransfers { return openTransfers }
        let transfers = try Transfers(store: openStore(), folder: folder.path)
        openTransfers = transfers
        return transfers
    }

    private func openStore() throws -> BoundStore {
        if let store { return store }
        // Whatever still goes on after everything was deleted mustn't bring anything back.
        guard try savedKeys() != nil else { throw BoundError.Unavailable }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try excludeFromBackup(folder)
        let opened = try BoundStore.open(path: folder.appending(path: "bound-2.sqlite").path)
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
        static let keys = "device-keys-2"
        /// P-256 only, before 0.5.0.
        static let oldKeys = "device-keys"
        static let words = "recovery-words-"
        /// Words from a change that never finished have another ID, so they're never shown.
        static func words(_ keyID: String) -> String { words + keyID }
        static let secret = "owner-secret-"
        /// Who may send with them, when they were made, and which kind they are. Two batches can be
        /// made in the same second, so each name ends differently.
        static func prekeys(_ batch: NewPrekeySecrets) -> String {
            prekeys(from: batch.sender) + "\(batch.time)-\(batch.isFallback ? fallback : "once")-\(UUID().uuidString)"
        }
        static let prekeys = "prekeys-"
        static let fallback = "fallback"
        static func prekeys(from sender: Data) -> String {
            prekeys + sender.map { String(format: "%02x", $0) }.joined() + "-"
        }
        static func time(of name: String, from device: String) -> UInt64? {
            name.dropFirst(device.count).split(separator: "-").first.flatMap { UInt64($0) }
        }
    }
}
