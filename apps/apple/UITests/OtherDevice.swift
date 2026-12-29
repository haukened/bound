import CryptoKit
import Foundation

/// A second device for the app to pair with. It uses the app's own core and networking, but
/// software keys, and says yes to everything.
@MainActor
final class OtherDevice {
    private(set) var ending: PairingEnding?
    private(set) var finished = false
    private(set) var askedAbout: String?

    private let keys: [P256.Signing.PrivateKey]
    private let agreement = P256.KeyAgreement.PrivateKey()
    private let store: BoundStore
    private var identity: Identity?
    private var secrets: [NewSecret] = []
    private var nearby: Nearby?
    private lazy var storage = Storage(store: store)
    private var pairing: Pairing?
    private var link: PairingLink?
    private var clock: Task<Void, Never>?

    /// Not set up yet, unless `named` says what it's called on an identity of its own.
    init(setUpAs name: String? = nil) throws {
        keys = [P256.Signing.PrivateKey(), P256.Signing.PrivateKey()]
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        store = try BoundStore.open(path: folder.appending(path: "bound.sqlite").path)
        if let name {
            let change = try newIdentity(keys: publicKeys, name: name, now: 1_800_000_000).change
            secrets = [change.newSecret()!]
            identity = try change.finish(store: store, signature: sign(change.toSign()))
        }
    }

    /// Starts showing a typed code, and returns it.
    func showDigits(name: String = "My Mac") throws -> String {
        let party = try identity.map { try PairingParty.existing(identity: $0) } ?? PairingParty.newDevice(keys: publicKeys, name: name)
        let pairing = try Pairing.showDigits(party: party)
        let link = PairingLink { [weak self] in self?.handle($0) }
        (self.pairing, self.link) = (pairing, link)
        try link.listen(as: pairing.serviceName()!)
        clock = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(250))
                self?.run(pairing.tick())
            }
        }
        return pairing.digits()!
    }

    /// Goes on the network as one of the owner's devices, once paired.
    func meetOthers() throws {
        let keys = keys[0]
        let nearby = Nearby(storage: storage) { [weak self] in try? self?.load() }
        self.nearby = nearby
        try load()
        nearby.use(identity!, signer: Signer(key: keys))
    }

    var deviceCount: Int { identity?.devices().count ?? 0 }
    var isInConflict: Bool { identity?.conflict() != nil }
    var isRemoved: Bool { identity?.isRemoved() ?? false }
    /// Whether the app has sent keys to encrypt files with.
    var hasPrekeys: Bool { storage.batches >= 2 }
    var isNearAnother: Bool { nearby?.devices.isEmpty == false }

    /// Removes the app's device.
    func removeOther() throws {
        let other = identity!.devices().first { !$0.isThisDevice }!
        let change = try identity!.removeDevice(device: other.id, now: UInt64(Date.now.timeIntervalSince1970))
        secrets.append(change.newSecret()!)
        _ = try change.finish(store: store, signature: sign(change.toSign()))
        try load()
        nearby?.use(identity!, signer: Signer(key: keys[0]))
    }

    func load() throws {
        identity = try store.identity(keys: publicKeys, secrets: secrets.map(\.bytes))
    }

    func stop() {
        nearby?.stop()
        clock?.cancel()
        link?.stop()
    }

    private func handle(_ event: PairingLink.Event) {
        guard let pairing else { return }
        switch event {
        case .listening, .connection(.notAllowed): break
        case .connection(.opened(let connection)): run(pairing.opened(connection: connection))
        case .connection(.received(let connection, let bytes)): run(pairing.received(connection: connection, bytes: bytes))
        case .connection(.closed(let connection)): pairing.closed(connection: connection)
        }
    }

    private func run(_ steps: [PairingStep]) {
        guard let pairing else { return }
        for step in steps {
            switch step {
            case .send(let connection, let bytes): link?.send(bytes, on: connection)
            case .close(let connection): link?.close(connection)
            case .askToAdd(let name, _), .askToJoin(let name):
                askedAbout = name
                run(pairing.accept(now: UInt64(Date.now.timeIntervalSince1970)))
            case .sign(let bytes): run(pairing.signed(signature: try! sign(bytes)))
            case .save(let new):
                secrets += new
                run(try! pairing.save(store: store))
            case .finished: finished = true
            case .ended(let ending): self.ending = ending
            case .hideCode, .waitFor: break
            }
        }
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

@MainActor
private final class Storage: NearbyStorage {
    let store: BoundStore
    /// How many batches of prekeys came.
    private(set) var batches = 0
    init(store: BoundStore) { self.store = store }

    func sayPrekeysLeft(on connection: NearbyConnection) throws -> [NearbyStep] { try connection.sayPrekeysLeft(store: store) }
    func sendPrekeys(_ secrets: [NewPrekeySecrets], on connection: NearbyConnection) -> [NearbyStep] { connection.sendPrekeys() }
    func keepPrekeys(from connection: NearbyConnection) throws {
        try connection.keepPrekeys(store: store)
        batches += 1
    }
    /// With only two devices, one is always removed by the other, so no new secret ever arrives.
    func save(_ connection: NearbyConnection, secrets: [SealedOwnerSecret]) throws -> [NearbyStep] {
        precondition(secrets.isEmpty)
        return try connection.save(store: store)
    }
    func noteConflict(on connection: NearbyConnection) throws { try connection.noteConflict(store: store) }
    func noteContact(on connection: NearbyConnection) throws {
        try connection.noteContact(store: store, now: UInt64(Date.now.timeIntervalSince1970))
    }
}
