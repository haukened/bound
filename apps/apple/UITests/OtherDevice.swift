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

    func stop() {
        clock?.cancel()
        link?.stop()
    }

    private func handle(_ event: PairingLink.Event) {
        guard let pairing else { return }
        switch event {
        case .listening, .notAllowed: break
        case .opened(let connection): run(pairing.opened(connection: connection))
        case .received(let connection, let bytes): run(pairing.received(connection: connection, bytes: bytes))
        case .closed(let connection): pairing.closed(connection: connection)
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
            case .save: run(try! pairing.save(store: store))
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
