import Foundation
import Observation

private let log = Log("nearby")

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
    func openFileKey(_ key: SealedFileKey, on connection: NearbyConnection) async throws -> [NearbyStep]
    /// Moves a file that arrived to where the owner keeps them.
    func place(_ file: ArrivedFile, on connection: NearbyConnection) async throws -> [NearbyStep]
    /// Takes in the list of people if it arrived, and sends this device's if the other lacks it.
    func exchangePeople(on connection: NearbyConnection) async throws -> [NearbyStep]
}

/// A file that's here and genuine.
struct ArrivedFile: Sendable {
    let transfer: Data
    let path: String
    let name: String
    /// What the sender says it is.
    var mediaType: String?
}

/// How far a file is.
struct FileProgress: Sendable {
    /// Whether iOS goes on with it while Bound is closed.
    var isBySystem = false
    let transfer: Data
    let isSending: Bool
    let bytes: UInt64
}

/// Does one connection's work in order and off the main thread, since files keep it busy.
private struct Worker {
    typealias Work = @Sendable () async -> [NearbyStep]
    private let queue: AsyncStream<Work>.Continuation

    init(_ carryOut: @escaping @MainActor ([NearbyStep]) -> Void) {
        let (stream, queue) = AsyncStream.makeStream(of: Work.self)
        self.queue = queue
        Task.detached {
            for await work in stream {
                let steps = await work()
                await carryOut(steps)
            }
        }
    }

    func add(_ work: @escaping Work) { queue.yield(work) }
    func stop() { queue.finish() }
}

/// Finds the owner's other devices on the network, and keeps them all knowing the same.
@MainActor @Observable
final class Nearby {
    /// The IDs of devices that can be reached directly now.
    private(set) var devices: Set<Data> = [] { didSet { if devices != oldValue { devicesChanged() } } }
    @ObservationIgnored var devicesChanged: () -> Void = {}
    /// Whether the user lets Bound use the local network.
    private(set) var isAllowed = true
    /// Whether Wi-Fi is off and there's no other network, so that no device can be near.
    private(set) var isCutOff = false

    private struct Session {
        let connection: NearbyConnection
        let worker: Worker
        /// The advertised name it was made to, or `nil` if the other device connected.
        let name: String?
        var device: Data?
        /// The logs were compared, and there's nothing to do until one changes.
        var isSettled = false
        /// How many bytes arrived that the worker hasn't seen yet.
        var unread = 0
        /// Files that were about to go over it, or did.
        var files: Set<Data> = []
        /// Some of a file went over it.
        var hasMoved = false
    }

    typealias MakeLink = @MainActor (@escaping (NearbyLink.Event) -> Void) -> any Link

    @ObservationIgnored private let makeLink: MakeLink
    @ObservationIgnored private let storage: any NearbyStorage
    /// Something was saved, so load it again.
    @ObservationIgnored private let changed: () async -> Void
    /// The list of transfers changed, or a file moved.
    @ObservationIgnored private let moved: (FileProgress?) -> Void
    /// Whether a device has something to send to this one, or this one to it.
    @ObservationIgnored private let hasWork: (Data) -> Bool
    @ObservationIgnored private var identity: Identity?
    @ObservationIgnored private var signer: (any DeviceSigner)?
    @ObservationIgnored private var transfers: Transfers?
    @ObservationIgnored private var link: (any Link)?
    @ObservationIgnored private var clock: Task<Void, Never>?
    @ObservationIgnored private var sessions: [UInt64: Session] = [:]
    @ObservationIgnored private var names: Set<String> = []
    /// Names that were connected to already, with their device once it's known.
    @ObservationIgnored private var tried: [String: Data?] = [:]
    @ObservationIgnored private var ownNames: Set<String> = []
    @ObservationIgnored private var period: UInt64 = 0
    /// The connection that brought the change that is being loaded.
    @ObservationIgnored private var source: UInt64?
    /// How often in a row a connection to a device broke before anything of a file went over it.
    @ObservationIgnored private var failures: [Data: Int] = [:]
    /// When a connection with files last ended.
    @ObservationIgnored private(set) var lastMoved: ContinuousClock.Instant?
    /// How many files are being put in their place.
    @ObservationIgnored private var placing = 0

    /// Files that go over a connection now, are about to, or did before.
    var carried: Set<Data> { sessions.values.reduce(into: []) { $0.formUnion($1.files) } }
    var isPlacing: Bool { placing > 0 }

    init(
        storage: any NearbyStorage, changed: @escaping () async -> Void,
        moved: @escaping (FileProgress?) -> Void = { _ in }, hasWork: @escaping (Data) -> Bool = { _ in false },
        makeLink: @escaping MakeLink = { NearbyLink(handle: $0) }
    ) {
        (self.storage, self.changed, self.moved, self.hasWork, self.makeLink) = (storage, changed, moved, hasWork, makeLink)
    }

    /// The owner sent, accepted or stopped something. Tells the devices that are connected, and
    /// connects to the others that it concerns.
    func updateTransfers() {
        for (number, session) in sessions { add(on: number) { try session.connection.updateTransfers() } }
        for (name, device) in tried {
            guard let device, hasWork(device), !sessions.values.contains(where: { $0.device == device }) else { continue }
            tried[name] = nil
        }
        connect()
    }

    /// Starts, or goes on with a newer identity.
    func use(_ identity: Identity, signer: any DeviceSigner, transfers: Transfers) {
        let isSame = self.identity?.version() == identity.version()
        (self.identity, self.signer, self.transfers) = (identity, signer, transfers)
        guard link != nil else { return start() }
        // Whoever stays connected hears what changed about people.
        defer { for (number, session) in sessions { exchangePeople(on: number, session.connection) } }
        guard !isSame else { return }
        // Tells everyone what changed, except the device that it came from.
        let kept = sessions.filter { $0.key == source }
        link?.closeAll(except: source)
        for (number, session) in sessions where number != source {
            if !session.files.isEmpty { lastMoved = .now }
            letGo(of: session)
        }
        sessions = kept
        tried = tried.filter { name, _ in kept.values.contains { $0.name == name } }
        advertise()
        connect()
    }

    func stop() {
        clock?.cancel()
        link?.stop()
        for session in sessions.values { session.worker.stop() }
        (link, clock, identity, source) = (nil, nil, nil, nil)
        (sessions, names, tried, ownNames, devices, failures) = ([:], [], [:], [], [], [:])
    }

    private func start() {
        isAllowed = true
        isCutOff = !mayReachNetwork()
        let link = makeLink { [weak self] in self?.handle($0) }
        do {
            guard let name = try newName() else { return }
            try link.start(as: name)
        } catch {
            return log.error("Not looking for devices", .error(error))
        }
        self.link = link
        log.debug("Looking for devices")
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
        // Each change would redraw what's on screen.
        let isCutOff = !mayReachNetwork()
        if isCutOff != self.isCutOff { self.isCutOff = isCutOff }
        if now / 900 != period { advertise() }
        for (number, session) in sessions { add(on: number) { session.connection.tick() } }
    }

    private func handle(_ event: NearbyLink.Event) {
        switch event {
        case .names(let names):
            log.debug("Names nearby", .number(names.count))
            self.names = names
            tried = tried.filter { names.contains($0.key) }
            connect()
            update()
        case .connection(.opened(let number)):
            if sessions[number] == nil, let identity, let signer {
                guard let transfers, let connection = try? NearbyConnection.accepting(identity: identity, signer: signer, transfers: transfers) else { return }
                log.debug("Another device connected", .number(Int(number)))
                sessions[number] = Session(connection: connection, worker: worker(for: number), name: nil)
            }
            if let session = sessions[number] { add(on: number) { session.connection.opened() } }
        case .connection(.received(let number, let bytes)):
            guard let session = sessions[number] else { return }
            sessions[number]?.unread += bytes.count
            if session.unread > Self.mostUnread { link?.hold(number, true) }
            add(on: number) { [weak self] in
                let steps = session.connection.received(bytes: bytes)
                await self?.read(bytes.count, on: number)
                return steps
            }
        case .connection(.closed(let number)):
            // What arrived before still counts, and may be the reason for closing.
            sessions[number]?.worker.add { [weak self] in
                await self?.ended(number)
                return []
            }
        case .connection(.notAllowed):
            log.notice("Local Network is off")
            isAllowed = false
        }
    }

    /// Connects to every device of the owner that hasn't been tried. Both sides do, because only
    /// the one that connects learns which name belongs to which device.
    private func connect() {
        guard let identity, let signer, let transfers, let link else { return }
        for name in names where tried[name] == nil && !ownNames.contains(name) {
            guard let secret = identity.recognize(name: name, now: now),
                  let connection = try? NearbyConnection.connecting(identity: identity, signer: signer, secret: secret, transfers: transfers),
                  let number = link.connect(to: name)
            else { continue }
            log.debug("Connecting", .number(Int(number)))
            tried[name] = .some(nil)
            sessions[number] = Session(connection: connection, worker: worker(for: number), name: name)
        }
    }

    private func ended(_ number: UInt64) {
        guard let session = sessions.removeValue(forKey: number) else { return }
        log.debug("Connection ended", .number(Int(number)))
        update()
        if let device = session.device, !session.files.isEmpty {
            // It may have broken off in the middle of a file, or just before.
            lastMoved = .now
            letGo(of: session) { [weak self] in self?.updateTransfers(with: device) }
            let tries = session.hasMoved ? 0 : failures[device, default: 0]
            failures[device] = session.hasMoved ? 0 : tries + 1
            return after(.seconds(5 << min(tries, 6))) { if $0.hasWork(device) { $0.updateTransfers() } }
        }
        letGo(of: session)
        guard let name = session.name, session.device == nil, !session.isSettled else { return }
        after(.seconds(5)) { nearby in
            guard nearby.tried[name] == .some(nil), !nearby.sessions.values.contains(where: { $0.name == name }) else { return }
            nearby.tried[name] = nil
            nearby.connect()
        }
    }

    /// Has the worker finish, and then lets other connections go on with the files.
    private func letGo(of session: Session, then act: @escaping @MainActor @Sendable () -> Void = {}) {
        session.worker.add {
            _ = session.connection.close()
            await act()
            return []
        }
        session.worker.stop()
    }

    /// Goes on over connections that are still open.
    private func updateTransfers(with device: Data) {
        for (number, session) in sessions where session.device == device { add(on: number) { try session.connection.updateTransfers() } }
    }

    private func after(_ time: Duration, _ act: @escaping @MainActor (Nearby) -> Void) {
        Task { [weak self] in
            try? await Task.sleep(for: time)
            if let self, self.link != nil { act(self) }
        }
    }

    private static let mostUnread = 4 << 20

    private func read(_ bytes: Int, on number: UInt64) {
        guard var session = sessions[number] else { return }
        session.unread -= bytes
        sessions[number] = session
        if session.unread <= Self.mostUnread { link?.hold(number, false) }
    }

    private func worker(for number: UInt64) -> Worker {
        Worker { [weak self] in self?.run($0, on: number) }
    }

    /// Has the connection's worker do this next. If it fails, a later connection may do better.
    private func add(on number: UInt64, _ work: @escaping @Sendable () async throws -> [NearbyStep]) {
        sessions[number]?.worker.add {
            do { return try await work() } catch {
                log.error("Not done", .error(error))
                return []
            }
        }
    }

    private func exchangePeople(on number: UInt64, _ connection: NearbyConnection) {
        add(on: number) { [storage] in try await storage.exchangePeople(on: connection) }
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
                log.debug("Knows the device", .number(Int(number)), .device(device))
                sessions[number]?.device = device
                if let name = session.name { tried[name] = device }
                update()
                note(session.connection)
                add(on: number) { [storage] in try await storage.sayPrekeysLeft(on: session.connection) }
                exchangePeople(on: number, session.connection)
                add(on: number) { try session.connection.updateTransfers() }
            case .otherIsCurrent: note(session.connection)
            case .conflict:
                sessions[number]?.isSettled = true
                note(session.connection, isConflict: true)
            case .otherRemoved, .thisRemoved: sessions[number]?.isSettled = true
            case .savePrekeys(let secrets):
                add(on: number) { [storage] in try await storage.sendPrekeys(secrets, on: session.connection) }
            case .keepPrekeys:
                add(on: number) { [storage] in
                    try await storage.keepPrekeys(from: session.connection)
                    return []
                }
            case .peopleArrived: exchangePeople(on: number, session.connection)
            // Afterwards, `use` tells the others.
            case .peopleChanged: Task { await changed() }
            // The app doesn't connect to people yet.
            case .readyWithPerson, .askTheirRelay: break
            case .transfersChanged: moved(nil)
            case .openFileKey(let key):
                add(on: number) { [storage] in try await storage.openFileKey(key, on: session.connection) }
            case .started(let transfer): sessions[number]?.files.insert(transfer)
            case .sendMore:
                link?.whenSent(on: number) { [weak self] in self?.add(on: number) { session.connection.sendMore() } }
            case .progress(let transfer, let isSending, let bytes):
                sessions[number]?.hasMoved = true
                moved(FileProgress(transfer: transfer, isSending: isSending, bytes: bytes))
            case .placeFile(let transfer, let path, let name):
                let file = ArrivedFile(transfer: transfer, path: path, name: name)
                placing += 1
                add(on: number) { [weak self, storage] in
                    do {
                        let steps = try await storage.place(file, on: session.connection)
                        await self?.placed()
                        return steps
                    } catch {
                        await self?.placed()
                        throw error
                    }
                }
            }
        }
    }

    /// The connection can end while a file is put in its place, and then says nothing about it.
    private func placed() {
        placing -= 1
        moved(nil)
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
                log.notice("Not saved", .error(error))
                run(connection.close(), on: number)
            }
        }
    }

    private func note(_ connection: NearbyConnection, isConflict: Bool = false) {
        Task {
            do {
                if isConflict { try await storage.noteConflict(on: connection) } else { try await storage.noteContact(on: connection) }
                await changed()
            } catch {
                log.error("Not noted", .error(error))
            }
        }
    }

    private var now: UInt64 { UInt64(Date.now.timeIntervalSince1970) }
}
