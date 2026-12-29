import Foundation
import Observation
import OSLog

private let log = Logger(subsystem: "us.hauken.bound", category: "nearby")

/// What `Nearby` needs from whatever keeps this device's data.
protocol NearbyStorage: Sendable {
    /// Opens and saves the secrets, then saves the log.
    func save(_ connection: NearbyConnection, secrets: [SealedOwnerSecret]) async throws -> [NearbyStep]
    func noteContact(on connection: NearbyConnection) async throws
    func noteConflict(on connection: NearbyConnection) async throws
    func sayPrekeysLeft(on connection: NearbyConnection) async throws -> [NearbyStep]
    /// Saves the secrets, then sends the public keys.
    func sendPrekeys(_ secrets: [NewPrekeySecrets], on connection: NearbyConnection) async throws -> [NearbyStep]
    func keepPrekeys(from connection: NearbyConnection) async throws
}

/// Finds the owner's other devices on the network, and keeps them all knowing the same.
@MainActor @Observable
final class Nearby {
    /// The IDs of devices that can be reached directly now.
    private(set) var devices: Set<Data> = []
    /// Whether the user lets Bound use the local network.
    private(set) var isAllowed = true

    private struct Session {
        let connection: NearbyConnection
        /// The advertised name it was made to, or `nil` if the other device connected.
        let name: String?
        var device: Data?
        /// The logs were compared, and there's nothing to do until one changes.
        var isSettled = false
    }

    @ObservationIgnored private let storage: any NearbyStorage
    /// Something was saved, so load it again.
    @ObservationIgnored private let changed: () async -> Void
    @ObservationIgnored private var identity: Identity?
    @ObservationIgnored private var signer: (any DeviceSigner)?
    @ObservationIgnored private var link: NearbyLink?
    @ObservationIgnored private var clock: Task<Void, Never>?
    @ObservationIgnored private var sessions: [UInt64: Session] = [:]
    @ObservationIgnored private var names: Set<String> = []
    /// Names that were connected to already, with their device once it's known.
    @ObservationIgnored private var tried: [String: Data?] = [:]
    @ObservationIgnored private var ownNames: Set<String> = []
    @ObservationIgnored private var period: UInt64 = 0
    /// The connection that brought the change that is being loaded.
    @ObservationIgnored private var source: UInt64?

    init(storage: any NearbyStorage, changed: @escaping () async -> Void) {
        self.storage = storage
        self.changed = changed
    }

    /// Starts, or goes on with a newer identity.
    func use(_ identity: Identity, signer: any DeviceSigner) {
        let isSame = self.identity?.version() == identity.version()
        (self.identity, self.signer) = (identity, signer)
        guard link != nil else { return start() }
        guard !isSame else { return }
        // Tells everyone what changed, except the device that it came from.
        let kept = sessions.filter { $0.key == source }
        link?.closeAll(except: source)
        sessions = kept
        tried = tried.filter { name, _ in kept.values.contains { $0.name == name } }
        advertise()
        connect()
    }

    func stop() {
        clock?.cancel()
        link?.stop()
        (link, clock, identity, source) = (nil, nil, nil, nil)
        (sessions, names, tried, ownNames, devices) = ([:], [], [:], [], [])
    }

    private func start() {
        isAllowed = true
        let link = NearbyLink { [weak self] in self?.handle($0) }
        do {
            guard let name = try newName() else { return }
            try link.start(as: name)
        } catch {
            return log.error("Not looking for devices: \(error, privacy: .public)")
        }
        self.link = link
        clock = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(1))
                self?.tick()
            }
        }
    }

    private func newName() throws -> String? {
        period = now / 900
        let name = try identity?.advertisedName(now: now)
        if let name { ownNames.insert(name) }
        return name
    }

    private func advertise() {
        if let name = try? newName() { link?.rename(to: name) }
    }

    private func tick() {
        if now / 900 != period { advertise() }
        for (number, session) in sessions { run(session.connection.tick(), on: number) }
    }

    private func handle(_ event: NearbyLink.Event) {
        switch event {
        case .names(let names):
            self.names = names
            tried = tried.filter { names.contains($0.key) }
            connect()
            update()
        case .connection(.opened(let number)):
            if sessions[number] == nil, let identity, let signer {
                guard let connection = try? NearbyConnection.accepting(identity: identity, signer: signer) else { return }
                sessions[number] = Session(connection: connection, name: nil)
            }
            if let session = sessions[number] { run(session.connection.opened(), on: number) }
        case .connection(.received(let number, let bytes)):
            if let session = sessions[number] { run(session.connection.received(bytes: bytes), on: number) }
        case .connection(.closed(let number)):
            ended(number)
        case .connection(.notAllowed):
            isAllowed = false
        }
    }

    /// Connects to every device of the owner that hasn't been tried. Both sides do, because only
    /// the one that connects learns which name belongs to which device.
    private func connect() {
        guard let identity, let signer, let link else { return }
        for name in names where tried[name] == nil && !ownNames.contains(name) {
            guard let secret = identity.recognize(name: name, now: now),
                  let connection = try? NearbyConnection.connecting(identity: identity, signer: signer, secret: secret),
                  let number = link.connect(to: name)
            else { continue }
            tried[name] = .some(nil)
            sessions[number] = Session(connection: connection, name: name)
        }
    }

    private func ended(_ number: UInt64) {
        guard let session = sessions.removeValue(forKey: number) else { return }
        update()
        guard let name = session.name, session.device == nil, !session.isSettled else { return }
        Task { [weak self] in
            try? await Task.sleep(for: .seconds(5))
            guard let self, self.tried[name] == .some(nil), !self.sessions.values.contains(where: { $0.name == name }) else { return }
            self.tried[name] = nil
            self.connect()
        }
    }

    private func update() {
        let found = Set(tried.values.compactMap { $0 }).union(sessions.values.compactMap(\.device))
        if found != devices { devices = found }
    }

    private func run(_ steps: [NearbyStep], on number: UInt64) {
        for step in steps {
            guard let session = sessions[number] else { return }
            switch step {
            case .send(let bytes): link?.send(bytes, on: number)
            case .close:
                link?.close(number)
                ended(number)
            case .save(let secrets): save(secrets, session.connection, number)
            case .ready(let device):
                sessions[number]?.device = device
                if let name = session.name { tried[name] = device }
                update()
                note(session.connection)
                exchangePrekeys(on: number) { [storage] in try await storage.sayPrekeysLeft(on: session.connection) }
            case .otherIsCurrent: note(session.connection)
            case .conflict:
                sessions[number]?.isSettled = true
                note(session.connection, isConflict: true)
            case .otherRemoved, .thisRemoved: sessions[number]?.isSettled = true
            case .savePrekeys(let secrets):
                exchangePrekeys(on: number) { [storage] in try await storage.sendPrekeys(secrets, on: session.connection) }
            case .keepPrekeys:
                exchangePrekeys(on: number) { [storage] in
                    try await storage.keepPrekeys(from: session.connection)
                    return []
                }
            }
        }
    }

    private func save(_ secrets: [SealedOwnerSecret], _ connection: NearbyConnection, _ number: UInt64) {
        Task {
            do {
                let steps = try await storage.save(connection, secrets: secrets)
                run(steps, on: number)
                source = number
                await changed()
                source = nil
            } catch {
                // Usually another connection saved the same change first.
                log.notice("Not saved: \(error, privacy: .public)")
                run(connection.close(), on: number)
            }
        }
    }

    /// If it fails, the next connection makes up for it.
    private func exchangePrekeys(on number: UInt64, _ work: @escaping @Sendable () async throws -> [NearbyStep]) {
        Task {
            do { run(try await work(), on: number) } catch {
                log.error("No prekeys exchanged: \(error, privacy: .public)")
            }
        }
    }

    private func note(_ connection: NearbyConnection, isConflict: Bool = false) {
        Task {
            do {
                if isConflict { try await storage.noteConflict(on: connection) } else { try await storage.noteContact(on: connection) }
                await changed()
            } catch {
                log.error("Not noted: \(error, privacy: .public)")
            }
        }
    }

    private var now: UInt64 { UInt64(Date.now.timeIntervalSince1970) }
}
