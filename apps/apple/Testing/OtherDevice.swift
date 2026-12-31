import CryptoKit
import Foundation
#if os(macOS)
@testable import Bound
#endif

/// A second device for the app to pair with, the owner's or somebody else's. It uses the app's own core
/// and networking, but software keys, and says yes to everything unless told otherwise.
@MainActor
final class OtherDevice {
    private(set) var ending: PairingEnding?
    private(set) var finished = false
    private(set) var askedAbout: String?
    /// What its user does when asked about somebody.
    enum Answer { case yes, no, wait }
    var answer = Answer.yes
    /// Whether it leaves at the worst moment, when the app has saved a person and this device hasn't.
    var leavesBeforeSaving = false

    /// Whether it says nothing after its first message, though it's there.
    var isSilent = false
    /// How many connections for adding there were.
    private(set) var connections = 0

    private let keys: [P256.Signing.PrivateKey]
    private let agreement = P256.KeyAgreement.PrivateKey()
    private let store: BoundStore
    private var identity: Identity? { didSet { storage.identity = identity } }
    private var secrets: [NewSecret] = []
    /// The recovery words, on the owner's first device.
    private(set) var words = ""
    private var nearby: Nearby?
    private var relay: RelayLink?
    private var peopleRelays: PeopleRelays?
    private lazy var storage = Storage(store: store, folder: folder, agreement: agreement)
    private let folder: URL
    private var pairing: Pairing?
    private var link: (any PairingCarrier)?
    private let makePairingLink: PairingLink.Make
    private var clock: Task<Void, Never>?

    /// Not set up yet, unless `named` says what it's called on an identity of its own.
    init(setUpAs name: String? = nil, makePairingLink: @escaping PairingLink.Make = { PairingLink(handle: $0) }) throws {
        self.makePairingLink = makePairingLink
        keys = [P256.Signing.PrivateKey(), P256.Signing.PrivateKey()]
        folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        store = try BoundStore.open(path: folder.appending(path: "bound.sqlite").path)
        if let name {
            let new = try newIdentity(keys: publicKeys, name: name, now: 1_800_000_000), change = new.change
            words = new.words.joined(separator: " ")
            secrets = [change.newSecret()!]
            identity = try change.finish(store: store, signature: sign(change.toSign()))
            storage.identity = identity
        }
    }

    /// Starts showing a typed code, and returns it.
    func showDigits(name: String = "My Mac") throws -> String {
        let party = try identity.map { try PairingParty.existing(identity: $0) } ?? PairingParty.newDevice(keys: publicKeys, name: name)
        let pairing = try Pairing.showDigits(party: party)
        try listen(for: pairing)
        return pairing.digits()!
    }

    /// Somebody else, whose device this is.
    convenience init(person name: String, makePairingLink: @escaping PairingLink.Make = { PairingLink(handle: $0) }) throws {
        try self.init(setUpAs: "Phone", makePairingLink: makePairingLink)
        try call(themselves: name)
    }

    func call(themselves name: String) throws { try identity!.setOwnName(store: store, signer: Signer(key: keys[0]), name: name) }

    /// Shows a typed code for adding a person, and returns it. With `beginning`, the code begins with that.
    func showDigitsToPerson(beginning: String = "") throws -> String {
        var pairing = try Pairing.showDigits(party: person())
        while !pairing.digits()!.hasPrefix(beginning) { pairing = try Pairing.showDigits(party: person()) }
        try listen(for: pairing)
        return pairing.digits()!
    }

    /// Shows a QR code for adding a person, and returns its text as it is now.
    func showCodeToPerson() throws -> String {
        let pairing = try Pairing.showCode(party: person())
        try listen(for: pairing)
        return pairing.codeText(addresses: [])!
    }

    /// The text of a QR code for adding one of the owner's devices. Nobody listens.
    func codeForDevice() throws -> String { try Pairing.showCode(party: .existing(identity: identity!)).codeText(addresses: [])! }

    /// Uses the digits or the QR code that the app shows for adding a person.
    func type(_ digits: String) throws { try find(with: Pairing.typed(party: person(), digits: digits, count: Count(), before: nil)) }
    func scan(_ text: String) throws { try find(with: Pairing.scanned(party: person(), text: text)) }

    /// Answers the question it was asked, after waiting.
    func agree() { run(pairing!.accept(now: UInt64(Date.now.timeIntervalSince1970))) }

    /// What this device knows about people.
    var people: People? { try? identity?.people(store: store, signer: Signer(key: keys[0])) }
    /// Renames somebody, or removes them.
    func rename(_ person: Data, to name: String) throws {
        try identity!.renamePerson(store: store, signer: Signer(key: keys[0]), person: person, name: name)
        tellOthers()
    }
    func remove(_ person: Data) throws {
        try identity!.removePerson(store: store, signer: Signer(key: keys[0]), person: person)
        tellOthers()
    }

    private func tellOthers() {
        guard let identity else { return }
        let signer = Signer(key: keys[0]), people = people
        nearby?.use(identity, signer: signer, transfers: storage.kept, people: isShown ? nearbyPeople : nil)
        relay?.use(identity, signer: signer)
        peopleRelays?.use(identity, signer: signer, people: Set(people?.people.map(\.id) ?? []))
    }

    private func updateTransfers() {
        nearby?.updateTransfers()
        relay?.updateTransfers()
        peopleRelays?.updateTransfers()
    }

    /// Loads what was saved, and goes on with that.
    private func reload() {
        if (try? load()) != nil { tellOthers() }
    }

    /// Whether people nearby can see this device.
    var isShown = true { didSet { tellOthers() } }
    private var nearbyPeople: NearbyPeople? { try? identity?.nearbyPeople(store: store, signer: Signer(key: keys[0])) }
    /// The IDs of people who can be reached directly now.
    var peopleNearby: Set<Data> { nearby?.people ?? [] }
    /// The ID of the owner, as people know them.
    var ownerID: Data { identity!.id() }

    /// Each attempt needs a new one.
    private func person() throws -> PairingParty { try .person(identity: identity!, store: store, signer: Signer(key: keys[0])) }

    private func listen(for pairing: Pairing) throws {
        let link = start(pairing)
        try link.listen(as: pairing.serviceName()!, bluetooth: nil)
    }

    private func find(with pairing: Pairing) {
        start(pairing).find(at: pairing.nearbyAddresses(networks: attachedNetworks()), bluetooth: nil) { pairing.mayBeOther(serviceName: $0) }
    }

    private func start(_ pairing: Pairing) -> any PairingCarrier {
        clock?.cancel()
        link?.stop()
        (finished, ending, askedAbout) = (false, nil, nil)
        let link = makePairingLink { [weak self] in self?.handle($0) }
        (self.pairing, self.link) = (pairing, link)
        clock = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(250))
                self?.run(pairing.tick())
            }
        }
        return link
    }

    /// Adds another device of the same owner, without a network in between.
    func addDevice(_ other: OtherDevice, named name: String) async throws {
        try await add(other.publicKeys, named: name, sign: other.sign) { pairing, new in
            other.secrets += new
            return try pairing.save(store: other.store)
        }
        try load()
    }

    /// Adds somebody without a network in between, or adds them again.
    func add(_ other: OtherDevice) async throws {
        try await add(other.person(), sign: other.sign) { pairing, _ in try pairing.save(store: other.store) }
    }

    /// Adds whoever uses the app. `sign` and `save` do that device's part.
    func add(_ other: PairingParty, sign: (Data) async throws -> Data, save: (Pairing, [NewSecret]) async throws -> [PairingStep]) async throws {
        let mine = try Pairing.showDigits(party: person())
        try await connect(mine, with: Pairing.typed(party: other, digits: mine.digits()!, count: Count(), before: nil), sign: sign, save: save)
    }

    /// Adds a new device without a network in between. `sign` and `save` do that device's part.
    func add(_ keys: DeviceKeys, named name: String, sign: (Data) async throws -> Data, save: (Pairing, [NewSecret]) async throws -> [PairingStep]) async throws {
        let mine = try Pairing.showDigits(party: PairingParty.existing(identity: identity!))
        try await connect(mine, with: Pairing.typed(party: PairingParty.newDevice(keys: keys, name: name), digits: mine.digits()!, count: Count(), before: nil), sign: sign, save: save)
    }

    private func connect(_ mine: Pairing, with theirs: Pairing, sign: (Data) async throws -> Data, save: (Pairing, [NewSecret]) async throws -> [PairingStep]) async throws {
        (pairing, finished, ending) = (mine, false, nil)
        var forMe = mine.opened(connection: 1), forThem = theirs.opened(connection: 1)
        while !forMe.isEmpty || !forThem.isEmpty {
            if !forMe.isEmpty {
                let step = forMe.removeFirst()
                if case .send(_, let bytes) = step { forThem += theirs.received(connection: 1, bytes: bytes) } else { forMe += result(of: step) }
                continue
            }
            switch forThem.removeFirst() {
            case .send(_, let bytes): forMe += mine.received(connection: 1, bytes: bytes)
            case .askToAdd, .askToJoin, .askToAddPerson: forThem += theirs.accept(now: UInt64(Date.now.timeIntervalSince1970))
            case .sign(let bytes): forThem += theirs.signed(signature: try await sign(bytes))
            case .save(let secrets): forThem += try await save(theirs, secrets)
            case .ended(let ending): self.ending = ending
            case .close, .finished, .hideCode, .waitFor: break
            }
        }
    }

    /// Sends a file to the owner's other device.
    func send(_ file: URL, mediaType: String) throws -> TransferInfo {
        let other = identity!.devices().first { !$0.isThisDevice }!
        let now = UInt64(Date.now.timeIntervalSince1970)
        let toSend = FileToSend(path: file.path, name: file.lastPathComponent, mediaType: mediaType, thumbnail: nil, expiresAt: now + 3600)
        let sent = try storage.kept.send(
            identity: identity!, device: other.id, file: toSend, now: now, signer: Signer(key: keys[0]), progress: Patient()
        )
        updateTransfers()
        return sent
    }

    /// Sends a file to whichever of the owner's other devices it's saved on.
    func sendToAny(_ file: URL, mediaType: String) throws -> TransferInfo {
        let now = UInt64(Date.now.timeIntervalSince1970)
        let toSend = FileToSend(path: file.path, name: file.lastPathComponent, mediaType: mediaType, thumbnail: nil, expiresAt: now + 3600)
        let sent = try storage.kept.sendToAny(identity: identity!, file: toSend, now: now, signer: Signer(key: keys[0]), progress: Patient())
        updateTransfers()
        return sent
    }

    func send(folder: URL) throws -> TransferInfo {
        let other = identity!.devices().first { !$0.isThisDevice }!
        let now = UInt64(Date.now.timeIntervalSince1970)
        let sent = try storage.kept.sendFolder(
            identity: identity!, device: other.id, folder: .find(path: folder.path), expiresAt: now + 3600, now: now,
            signer: Signer(key: keys[0]), progress: Patient()
        )
        updateTransfers()
        return sent
    }

    /// Sends a file to somebody else.
    func send(_ file: URL, to person: Data, mediaType: String, thumbnail: Data? = nil) throws -> TransferInfo {
        let now = UInt64(Date.now.timeIntervalSince1970)
        let toSend = FileToSend(path: file.path, name: file.lastPathComponent, mediaType: mediaType, thumbnail: thumbnail, expiresAt: now + 3600)
        let sent = try storage.kept.sendToPerson(
            identity: identity!, person: person, file: toSend, now: now, signer: Signer(key: keys[0]), progress: Patient()
        )
        updateTransfers()
        return sent
    }

    /// Goes on the network as one of the owner's devices, once paired. People find it too.
    func meetOthers(makeLink: @escaping Nearby.MakeLink = { NearbyLink(handle: $0) }) throws {
        let nearby = Nearby(
            storage: storage, changed: { [weak self] in self?.reload() },
            hasWork: { [weak self] other in
                self?.files.contains { file in
                    let isForOther = if file.isForAny, file.isSending, case .device = other { true } else { file.otherSide == other }
                    return isForOther && file.status == (file.isSending ? .waiting : .accepted)
                } == true
            },
            makeLink: makeLink
        )
        self.nearby = nearby
        nearby.devicesChanged = { [weak self] in self?.updateTransfers() }
        nearby.askTheirRelay = { [weak self] in self?.peopleRelays?.hurry($0) }
        nearby.askOwnRelay = { [weak self] in self?.relay?.updateTransfers() }
        try load()
        tellOthers()
    }

    /// Has the owner's devices use a relay, from its code.
    func useRelay(_ text: String) async throws {
        let code = try RelayCode.read(text: text)
        let answer = try await RelayWeb.shared.send(code.registration(identity: identity!, signer: Signer(key: keys[0])))
        precondition(registrationProblem(status: answer.status, body: answer.body) == nil)
        let change = try code.useRelay(identity: identity!, now: UInt64(Date.now.timeIntervalSince1970))
        _ = try change.finish(store: store, signature: sign(change.toSign()))
        try load()
        tellOthers()
    }

    /// Has the owner's devices use no relay any more.
    func stopUsingRelay() throws {
        let change = try identity!.stopUsingRelay(now: UInt64(Date.now.timeIntervalSince1970))
        _ = try change.finish(store: store, signature: sign(change.toSign()))
        try load()
        tellOthers()
    }

    /// Gets somebody's identity back with their recovery words, through their relay.
    func recover(_ words: String, at address: String, named name: String) async throws {
        let recovery = try Recovery.start(words: words, address: address)
        while true {
            let answer = try await RelayWeb.shared.send(recovery.request(now: UInt64(Date.now.timeIntervalSince1970)))
            guard let found = try recovery.answered(status: answer.status, body: answer.body) else { continue }
            let new = try found.join(keys: publicKeys, name: name, now: UInt64(Date.now.timeIntervalSince1970))
            secrets += new.secrets
            _ = try new.change.finish(store: store, signature: sign(new.change.toSign()))
            return try load()
        }
    }

    /// Leaves the local network, and reaches the others only through the relay.
    func useOnlyRelay() throws {
        goAway()
        try useRelays()
    }

    /// Goes to the owner's relay, if there's one, and to those of other people.
    func useRelays() throws {
        relay = RelayLink(storage: storage, changed: { [weak self] in self?.reload() }, nearby: { [weak self] in
            self?.nearby.map { $0.devices.union($0.people) } ?? []
        })
        peopleRelays = PeopleRelays(
            storage: storage, changed: { [weak self] in self?.reload() }, nearby: { [weak self] in self?.nearby?.people ?? [] }
        )
        try load()
        tellOthers()
    }

    /// Turns its connection to every relay off. Files stay where they are.
    func leaveRelays() {
        relay?.stop()
        peopleRelays?.stop()
        (relay, peopleRelays) = (nil, nil)
    }

    var relayAddress: String? { identity?.relay() }
    var isOnline: Bool { relay?.status == .online }
    /// Whether the owner's relay doesn't know them any more.
    var isForgotten: Bool { relay?.status == .unknown }

    /// Has the owner's relays delete the identity, and nothing else.
    func deleteAtRelays() async throws {
        for deletion in identity!.deletions(signer: Signer(key: keys[0])) {
            var step = deletion.start()
            while step != .gone {
                switch step {
                case .ask(let request):
                    let answer = try await RelayWeb.shared.send(request)
                    step = deletion.answered(status: answer.status, body: answer.body)
                case .confirm(let bytes): step = try deletion.confirmed(signature: sign(bytes))
                case .failed, .gone: preconditionFailure()
                }
            }
        }
    }

    var deviceCount: Int { identity?.devices().count ?? 0 }
    /// The IDs of the other devices.
    var others: [Data] { identity?.devices().filter { !$0.isThisDevice }.map(\.id) ?? [] }
    var isInConflict: Bool { identity?.conflict() != nil }
    var isRemoved: Bool { identity?.isRemoved() ?? false }
    /// Whether the app has sent keys to encrypt files with.
    var hasPrekeys: Bool { storage.batches >= 2 }
    /// Files that arrived, or that wait for an answer.
    var files: [TransferInfo] {
        identity.flatMap { try? storage.kept.list(identity: $0, now: UInt64(Date.now.timeIntervalSince1970)) } ?? []
    }
    var savesAutomatically: Bool {
        get { storage.savesAutomatically }
        set { storage.savesAutomatically = newValue }
    }
    func place(of name: String) -> URL { storage.inbox.appending(path: name) }
    func content(of name: String) -> Data? { try? Data(contentsOf: storage.inbox.appending(path: name)) }
    func accept(_ file: TransferInfo) throws {
        try storage.kept.accept(id: file.id)
        updateTransfers()
    }
    func decline(_ file: TransferInfo) throws {
        try storage.kept.decline(identity: identity!, signer: Signer(key: keys[0]), id: file.id, now: UInt64(Date.now.timeIntervalSince1970))
        updateTransfers()
    }
    func retry(_ file: TransferInfo) throws {
        try storage.kept.retry(id: file.id)
        updateTransfers()
    }
    func cancel(_ file: TransferInfo) throws {
        try storage.kept.cancel(id: file.id)
        updateTransfers()
    }
    var isNearAnother: Bool { nearby?.devices.isEmpty == false }

    /// Removes the app's device.
    func removeOther() throws {
        let other = identity!.devices().first { !$0.isThisDevice }!
        let change = try identity!.removeDevice(device: other.id, now: UInt64(Date.now.timeIntervalSince1970))
        secrets.append(change.newSecret()!)
        _ = try change.finish(store: store, signature: sign(change.toSign()))
        try load()
        tellOthers()
    }

    /// Changes what one of the owner's other devices may do.
    func limit(_ device: Data, _ rules: DeviceRules) throws {
        let change = try identity!.setRules(device: device, rules: rules, now: UInt64(Date.now.timeIntervalSince1970))
        _ = try change.finish(store: store, signature: sign(change.toSign()))
        try load()
        tellOthers()
    }

    /// Says something about the owner's other device. If that one does the same before they meet, there are two
    /// histories.
    func changeApart() throws { try limit(others[0], DeviceRules(sends: true, receives: true, usesRelay: true)) }

    /// Keeps this device's history.
    func settle(with words: String) throws {
        let settlement = try identity!.settle(keepThis: true, words: words)
        try storage.open(settlement.sealedSecrets())
        try settlement.finish(store: store)
        try load()
        tellOthers()
    }

    func load() throws {
        identity = try store.identity(keys: publicKeys, secrets: (secrets + storage.secrets).map(\.bytes))
    }

    /// Leaves the local network, until it meets the others again.
    func goAway() {
        nearby?.stop()
        nearby = nil
    }

    func stop() {
        nearby?.stop()
        leaveRelays()
        clock?.cancel()
        link?.stop()
    }

    private func handle(_ event: PairingLink.Event) {
        guard let pairing else { return }
        switch event {
        case .listening, .connection(.notAllowed): break
        case .connection(.opened(let connection)):
            connections += 1
            run(pairing.opened(connection: connection))
        case .connection(.received) where isSilent: break
        case .connection(.received(let connection, let bytes)): run(pairing.received(connection: connection, bytes: bytes))
        case .connection(.closed(let connection)): pairing.closed(connection: connection)
        }
    }

    private func run(_ steps: [PairingStep]) {
        for step in steps { run(result(of: step)) }
    }

    /// Does one step, and returns what's next.
    private func result(of step: PairingStep) -> [PairingStep] {
        guard let pairing else { return [] }
        switch step {
        case .send(let connection, let bytes): link?.send(bytes, on: connection)
        case .close(let connection): link?.close(connection)
        case .askToAdd(let name, _), .askToJoin(let name), .askToAddPerson(let name, _):
            askedAbout = name
            guard answer == .yes else { return answer == .no ? pairing.cancel() : [] }
            return pairing.accept(now: UInt64(Date.now.timeIntervalSince1970))
        case .sign(let bytes): return pairing.signed(signature: try! sign(bytes))
        case .save(let new):
            if leavesBeforeSaving { return pairing.cancel() }
            secrets += new
            return try! pairing.save(store: store)
        case .finished:
            finished = true
            tellOthers()
        case .ended(let ending): self.ending = ending
        case .hideCode, .waitFor: break
        }
        return []
    }

    private var publicKeys: DeviceKeys {
        DeviceKeys(
            signing: keys[0].publicKey.x963Representation,
            agreement: agreement.publicKey.x963Representation,
            admin: keys[1].publicKey.x963Representation,
            inHardware: false
        )
    }

    private func sign(_ bytes: Data) throws -> Data { try keys[1].signature(for: bytes).rawRepresentation }
}

private final class Signer: DeviceSigner {
    let key: P256.Signing.PrivateKey
    init(key: P256.Signing.PrivateKey) { self.key = key }
    func sign(message: Data) -> Data? { try? key.signature(for: message).rawRepresentation }
}

/// No test has this device type a wrong code.
private final class Count: WrongCodeCount {
    func kept() -> Data { Data() }
    func keep(count: Data) {}
    func uptime() -> Uptime { Uptime(restart: "", seconds: 0) }
}

private final class Patient: SealingProgress {
    func sealed(bytes: UInt64) -> Bool { true }
}

@MainActor
private final class Storage: NearbyStorage, RelayStorage {
    let store: BoundStore
    var identity: Identity?
    /// How many batches of prekeys came.
    private(set) var batches = 0
    let kept: Transfers
    let inbox: URL
    var savesAutomatically = false
    private let agreement: P256.KeyAgreement.PrivateKey
    private var prekeys: [Data] = []
    /// Those that came when others were removed.
    private(set) var secrets: [NewSecret] = []

    init(store: BoundStore, folder: URL, agreement: P256.KeyAgreement.PrivateKey) {
        (self.store, self.agreement) = (store, agreement)
        kept = try! Transfers(store: store, folder: folder.path)
        inbox = folder.appending(path: "Inbox")
        try! FileManager.default.createDirectory(at: inbox, withIntermediateDirectories: true)
    }

    func openFileKey(_ key: SealedFileKey, on connection: NearbyConnection) throws -> [NearbyStep] {
        try connection.fileKeyOpened(transfer: key.transfer, opened: open(key), saveAutomatically: savesAutomatically)
    }
    func openFileKey(_ key: SealedFileKey, on connection: RelayConnection) throws -> [RelayStep] {
        try connection.fileKeyOpened(transfer: key.transfer, opened: open(key), saveAutomatically: savesAutomatically)
    }
    private func open(_ key: SealedFileKey) throws -> OpenedFileKey {
        var recipient = try HPKE.Recipient(
            privateKey: agreement, ciphersuite: .P256_SHA256_AES_GCM_256, info: Data("bound/v1/transfer/device".utf8), encapsulatedKey: key.encapsulatedKey
        )
        let inner = try recipient.open(key.ciphertext, authenticating: key.context)
        // The core has the prekeys for people.
        if key.isFromPerson { return OpenedFileKey(inner: inner, prekey: Data()) }
        let found = prekeys.lazy.compactMap { batch in findPrekey(keys: batch, prekey: key.prekey).map { (batch, Int($0) * 32) } }.first
        let (batch, start) = found!
        return OpenedFileKey(inner: inner, prekey: Data(batch[start..<start + 32]))
    }
    func openNoteKey(_ keys: [SealedNoteKey], context: Data, on connection: RelayConnection) -> [RelayStep] {
        let opened = keys.lazy.compactMap { [agreement] key -> Data? in
            var recipient = try? HPKE.Recipient(
                privateKey: agreement, ciphersuite: .P256_SHA256_AES_GCM_256, info: Data("bound/v1/person/note".utf8), encapsulatedKey: key.encapsulatedKey
            )
            return try? recipient?.open(key.ciphertext, authenticating: context)
        }.first
        return connection.noteKeyOpened(key: opened)
    }
    func open(_ sealed: [SealedOwnerSecret]) throws {
        for secret in sealed {
            var recipient = try HPKE.Recipient(
                privateKey: agreement, ciphersuite: .P256_SHA256_AES_GCM_256, info: Data("bound/v1/owner-secrets".utf8), encapsulatedKey: secret.encapsulatedKey
            )
            secrets.append(NewSecret(number: secret.number, bytes: try recipient.open(secret.ciphertext)))
        }
    }
    func place(_ file: ArrivedFile, on connection: NearbyConnection) throws -> [NearbyStep] {
        try connection.placed(result: place(file))
    }
    func place(_ file: ArrivedFile, on connection: RelayConnection) throws -> [RelayStep] {
        try connection.placed(result: place(file))
    }
    private func place(_ file: ArrivedFile) throws -> PlaceResult {
        var file = file
        if let known = try kept.received(id: file.transfer), known.isFolder {
            file.name = known.name
            let hidden = inbox.appending(path: ".unpacking")
            _ = try saveFolder(file, by: hidden, in: inbox)
            try FileManager.default.removeItem(at: hidden)
        } else {
            _ = try placeFile(path: file.path, folder: inbox.path, name: file.name)
        }
        return .done
    }

    func sayPrekeysLeft(on connection: NearbyConnection) throws -> [NearbyStep] { try connection.sayPrekeysLeft(store: store) }
    func sendPrekeys(_ secrets: [NewPrekeySecrets], on connection: NearbyConnection) -> [NearbyStep] {
        prekeys += secrets.map(\.keys)
        return connection.sendPrekeys()
    }
    func publishPrekeys(_ secrets: [NewPrekeySecrets], on connection: RelayConnection) -> [RelayStep] {
        prekeys += secrets.map(\.keys)
        return connection.publishPrekeys()
    }
    func transfers() -> Transfers { kept }
    private var said: [String: Date] = [:]
    func farewells() -> [String: Date] { said }
    func keepFarewells(_ farewells: [String: Date]) { said = farewells }
    func keepPrekeys(from connection: NearbyConnection) throws {
        try connection.keepPrekeys(store: store)
        batches += 1
    }
    func save(_ connection: NearbyConnection, secrets: [SealedOwnerSecret]) throws -> [NearbyStep] {
        try open(secrets)
        return try connection.save(store: store)
    }
    func save(_ connection: RelayConnection, secrets: [SealedOwnerSecret]) throws {
        try open(secrets)
        try connection.save(store: store)
    }
    func exchangePeople(on connection: NearbyConnection) throws -> [NearbyStep] {
        try identity.map { try connection.exchangePeople(store: store, identity: $0) } ?? []
    }
    func noteConflict(on connection: RelayConnection) throws { try connection.noteConflict(store: store) }
    func noteConflict(on connection: NearbyConnection) throws { try connection.noteConflict(store: store) }
    func noteContact(on connection: NearbyConnection) throws {
        try connection.noteContact(store: store, now: UInt64(Date.now.timeIntervalSince1970))
    }
}
