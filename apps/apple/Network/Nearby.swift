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
    var name: String
    /// What the sender says it is.
    var mediaType: String?
    /// A packed folder from one of the owner's devices. `name` is the folder's own.
    var isFolder = false
}

/// Who's on the other side: one of the owner's devices, or any device of a person.
enum OtherSide: Hashable {
    case device(Data), person(Data)
}

extension TransferInfo {
    var otherSide: OtherSide { person.map(OtherSide.person) ?? .device(device) }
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

/// Finds the owner's other devices on the network, and keeps them all knowing the same. Also finds people,
/// and what goes to and comes from them are only files.
@MainActor @Observable
final class Nearby {
    /// The IDs of devices that can be reached directly now.
    private(set) var devices: Set<Data> = [] { didSet { if devices != oldValue { devicesChanged() } } }
    /// Also for people.
    @ObservationIgnored var devicesChanged: () -> Void = {}
    /// The IDs of people who can be reached directly now.
    private(set) var people: Set<Data> = [] { didSet { if people != oldValue { devicesChanged() } } }
    /// Somebody wants a file directly that may also be at their relay. It has 5 seconds to say whether
    /// another of their devices is getting it.
    @ObservationIgnored var askTheirRelay: (_ person: Data) -> Void = { _ in }
    /// The same for a file for any of the owner's devices, and the owner's own relay.
    @ObservationIgnored var askOwnRelay: () -> Void = {}
    /// The IDs of own devices with a version of Bound that doesn't know about people, as they were last met
    /// since the app started.
    private(set) var tooOldForPeople: Set<Data> = []
    /// The same for files for any of the owner's devices.
    private(set) var tooOldForAny: Set<Data> = []
    /// Whether the user lets Bound use the local network.
    private(set) var isAllowed = true
    /// Whether Wi-Fi is off and there's no other network, so that no device can be near.
    private(set) var isCutOff = false

    private struct Session {
        let connection: NearbyConnection
        let worker: Worker
        /// The advertised name it was made to, or the one that it stands for if a person connected.
        var name: String?
        var other: OtherSide?
        /// The logs were compared, and there's nothing to do until one changes.
        var isSettled = false
        /// How many bytes arrived that the worker hasn't seen yet.
        var unread = 0
        /// Files that were about to go over it, or did.
        var files: Set<Data> = []
        /// Some of a file went over it.
        var hasMoved = false
    }

    /// Whose a name is, as far as this device can tell from the name and its tags.
    private enum Owner {
        case own(secret: UInt32)
        case person(FoundPerson)
        case stranger
    }

    typealias MakeLink = @MainActor (@escaping (NearbyLink.Event) -> Void) -> any Link

    @ObservationIgnored private let makeLink: MakeLink
    @ObservationIgnored private let storage: any NearbyStorage
    /// Something was saved, so load it again.
    @ObservationIgnored private let changed: () async -> Void
    /// The list of transfers changed, or a file moved.
    @ObservationIgnored private let moved: (FileProgress?) -> Void
    /// Whether a device or person has something to send to this one, or this one to them.
    @ObservationIgnored private let hasWork: (OtherSide) -> Bool
    @ObservationIgnored private var identity: Identity?
    @ObservationIgnored private var signer: (any DeviceSigner)?
    @ObservationIgnored private var transfers: Transfers?
    /// Whom to recognize besides the owner's devices. `nil` if the owner doesn't want to be seen.
    @ObservationIgnored private var known: NearbyPeople?
    @ObservationIgnored private var link: (any Link)?
    @ObservationIgnored private var clock: Task<Void, Never>?
    @ObservationIgnored private var sessions: [UInt64: Session] = [:]
    @ObservationIgnored private var names: [String: [Data]] = [:]
    /// The records that a name has had, the last one first. With very many people, it takes turns with a few.
    @ObservationIgnored private var records: [String: [[Data]]] = [:]
    /// Names that were connected to already, with whose they are once that's known.
    @ObservationIgnored private var tried: [String: OtherSide?] = [:]
    @ObservationIgnored private var ownNames: Set<String> = []
    @ObservationIgnored private var ownName = ""
    /// The records that go with it.
    @ObservationIgnored private var turns = Turns([], now: .now)
    /// Looking at a name takes some work, and there can be hundreds of strangers.
    @ObservationIgnored private var owners: [String: (tags: [Data], owner: Owner)] = [:]
    @ObservationIgnored private var period: UInt64 = 0
    /// When to take a new name, in seconds since 1970.
    @ObservationIgnored private var nextName: UInt64 = 0
    @ObservationIgnored private var hellos = Hellos()
    /// The names of people in a crowd whom this device didn't connect to.
    @ObservationIgnored private var deferred: Set<String> = []
    /// The connection that brought the change that is being loaded.
    @ObservationIgnored private var source: UInt64?
    /// How often in a row a connection to somebody broke before anything of a file went over it.
    @ObservationIgnored private var failures: [OtherSide: Int] = [:]
    /// How often in a row a connection to a name ended before it was known whose it is. A person whose
    /// devices changed twice stays unknown until that's settled.
    @ObservationIgnored private var unknown: [String: Int] = [:]
    /// When a connection with files last ended.
    @ObservationIgnored private(set) var lastMoved: ContinuousClock.Instant?
    /// Whether `reload` is at work, and whether something else was saved since it began.
    @ObservationIgnored private var isLoading = false
    @ObservationIgnored private var loadsAgain = false
    /// How many files are being put in their place.
    @ObservationIgnored private var placing = 0

    /// Files that go over a connection now, are about to, or did before.
    var carried: Set<Data> { sessions.values.reduce(into: []) { $0.formUnion($1.files) } }
    var isPlacing: Bool { placing > 0 }

    init(
        storage: any NearbyStorage, changed: @escaping () async -> Void,
        moved: @escaping (FileProgress?) -> Void = { _ in }, hasWork: @escaping (OtherSide) -> Bool = { _ in false },
        makeLink: @escaping MakeLink = { NearbyLink(handle: $0) }
    ) {
        (self.storage, self.changed, self.moved, self.hasWork, self.makeLink) = (storage, changed, moved, hasWork, makeLink)
    }

    /// The owner sent, accepted or stopped something. Tells the devices that are connected, and
    /// connects to the others that it concerns.
    func updateTransfers() {
        for (number, session) in sessions { add(on: number) { try session.connection.updateTransfers() } }
        // Nobody waits for the other side to connect if there's a file.
        for (name, other) in hellos.awaited where hasWork(.person(other.person)) { tried[name] = nil }
        for (name, other) in tried {
            guard let other, hasWork(other) else { continue }
            let isConnected = sessions.values.contains {
                // Each of a person's devices should hear of it.
                if case .person = other { $0.name == name } else { $0.other == other }
            }
            if !isConnected { tried[name] = nil }
        }
        connect()
    }

    /// Starts, or goes on with a newer identity or list of people. Without `people`, none of them can see
    /// this device, and it doesn't look for them.
    func use(_ identity: Identity, signer: any DeviceSigner, transfers: Transfers, people: NearbyPeople?) {
        let isSame = self.identity?.version() == identity.version() && (known == nil) == (people == nil)
        let isKnownBySame = if let known, let people { known.advertisesSame(other: people) } else { true }
        (self.identity, self.signer, self.transfers, known) = (identity, signer, transfers, people)
        (owners, deferred) = ([:], [])
        if !isSame || !isKnownBySame { hellos.hasNews() }
        guard link != nil else { return start() }
        // Whoever stays connected hears what changed about people.
        defer { for (number, session) in sessions { exchangePeople(on: number, session.connection) } }
        guard !isSame else {
            // Lets go at once of whoever was removed.
            for (number, session) in sessions { add(on: number) { session.connection.tick() } }
            forgetStrangers()
            if !isKnownBySame { advertise() }
            return connect()
        }
        // Tells everyone what changed, except the device that it came from.
        let kept = sessions.filter { $0.key == source }
        link?.closeAll(except: source)
        for (number, session) in sessions where number != source {
            if !session.files.isEmpty { lastMoved = .now }
            letGo(of: session)
        }
        sessions = kept
        if people == nil { self.people = [] }
        tried = tried.filter { name, _ in kept.values.contains { $0.name == name } }
        advertise()
        connect()
    }

    func stop() {
        clock?.cancel()
        link?.stop()
        for session in sessions.values { session.worker.stop() }
        (link, clock, identity, known, source) = (nil, nil, nil, nil, nil)
        (sessions, names, tried, ownNames, devices, people, failures, unknown) = ([:], [:], [:], [], [], [], [:], [:])
        (owners, records, hellos, deferred) = ([:], [:], Hellos(), [])
    }

    /// Forgets people who were here and wouldn't be recognized any more.
    private func forgetStrangers() {
        tried = tried.filter { name, other in
            guard case .person = other else { return true }
            if case .person = owner(of: name) { return true } else { return false }
        }
        update()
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

    private func newName() throws -> AdvertisedName? {
        let now = self.now
        // If all devices did it at once, they would all connect at once too. Others accept a name for one
        // more period.
        nextName = (now / 900 + 1) * 900 + .random(in: 0...120)
        guard let identity else { return nil }
        let name = try identity.advertisedName(now: now)
        ownNames.insert(name)
        ownName = name
        turns = Turns(try identity.advertisedRecords(name: name, people: known, now: now), now: .now)
        return AdvertisedName(name: name, tags: turns.current)
    }

    private func advertise() {
        if let name = try? newName() { link?.rename(to: name) }
    }

    private func tick() {
        // Each change would redraw what's on screen.
        let isCutOff = !mayReachNetwork()
        if isCutOff != self.isCutOff { self.isCutOff = isCutOff }
        let now = self.now
        if now / 900 != period { (period, owners) = (now / 900, [:]) }
        // The clock may have been set back.
        if now >= nextName || now + 1800 < nextName { advertise() } else if let tags = turns.next(now: .now) { link?.rename(to: AdvertisedName(name: ownName, tags: tags)) }
        connect()
        for (number, session) in sessions { add(on: number) { session.connection.tick() } }
    }

    private func handle(_ event: NearbyLink.Event) {
        switch event {
        case .names(let names):
            log.debug("Names nearby", .number(names.count))
            self.names = names
            tried = tried.filter { names[$0.key] != nil }
            unknown = unknown.filter { names[$0.key] != nil }
            records = records.filter { names[$0.key] != nil }
            for (name, tags) in names where records[name]?.first != tags && !tags.isEmpty {
                records[name] = Array(([tags] + (records[name] ?? []).filter { $0 != tags }).prefix(Turns.most))
            }
            // Whoever was recognized by one record still is while another has its turn.
            owners = owners.filter { name, known in
                if case .person = known.owner { names[name] != nil } else { names[name] == known.tags }
            }
            deferred = deferred.filter { names[$0] != nil }
            hellos.keep { names[$0] != nil }
            connect()
            update()
        case .connection(.opened(let number)):
            if sessions[number] == nil, let identity, let signer {
                guard let transfers else { return }
                let connection: NearbyConnection
                do { connection = try .accepting(identity: identity, signer: signer, transfers: transfers, people: known) } catch {
                    // The other device tries again soon.
                    link?.close(number)
                    return failed(error)
                }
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

    /// Connects to every device of the owner that hasn't been tried, and to those of people that have a
    /// file for this one or the reverse, or that are due for a hello. With own devices, both sides do,
    /// because only the one that connects learns which name belongs to whom.
    private func connect() {
        guard link != nil else { return }
        let new = names.keys.filter { !ownNames.contains($0) && (tried[$0] == nil || hellos.awaited[$0] != nil || deferred.contains($0)) }
        guard !new.isEmpty else { return }
        lazy var people = countPeople()
        for name in new {
            do {
                switch owner(of: name) {
                case .stranger: continue
                case .own(let secret):
                    guard let identity, let signer, let transfers else { return }
                    connect(to: name, try .connecting(identity: identity, signer: signer, secret: secret, transfers: transfers))
                case .person(let found):
                    guard let identity, let signer, let transfers, let known else { return }
                    let isForFile = tried[name] == nil && hasWork(.person(found.person))
                    let decision = isForFile ? hellos.connectNow(name, to: found.person)
                        : hellos.decide(name, of: found.person, people: people, own: ownName, now: .now)
                    switch decision {
                    case .connect:
                        deferred.remove(name)
                        connect(to: name, try .toPerson(identity: identity, signer: signer, people: known, found: found, transfers: transfers))
                    case .wait: tried[name] = .some(nil)
                    case .met: tried[name] = .person(found.person)
                    case .leave:
                        deferred.insert(name)
                        if tried[name] != .person(found.person) { tried[name] = .person(found.person); update() }
                    }
                }
            } catch {
                return failed(error)
            }
        }
    }

    private func connect(to name: String, _ connection: NearbyConnection) {
        guard let number = link?.connect(to: name) else { return hellos.ended(name, hasMet: false, now: .now) }
        log.debug("Connecting", .number(Int(number)))
        if tried[name] == nil { tried[name] = .some(nil) }
        sessions[number] = Session(connection: connection, worker: worker(for: number), name: name)
    }

    private func owner(of name: String) -> Owner {
        if let owner = owners[name]?.owner { return owner }
        let (tags, now) = (names[name] ?? [], self.now)
        let owner: Owner = if let secret = identity?.recognize(name: name, now: now) {
            .own(secret: secret)
        } else if let known, let found = (records[name] ?? [tags]).lazy.compactMap({ known.recognize(name: name, tags: $0, now: now) }).first {
            .person(found)
        } else { .stranger }
        owners[name] = (tags, owner)
        return owner
    }

    /// How many different people are near, going by their tags.
    private func countPeople() -> Int {
        var people: Set<Data> = []
        for name in names.keys where !ownNames.contains(name) {
            if case .person(let found) = owner(of: name) { people.insert(found.person) }
        }
        return people.count
    }

    /// A connection couldn't begin. If something was saved meanwhile, it can with that.
    private func failed(_ error: any Error) {
        guard error as? BoundError == .Changed else { return log.error("Not connected", .error(error)) }
        after(.seconds(1)) { nearby in Task { await nearby.changed() } }
    }

    private func ended(_ number: UInt64) {
        guard let session = sessions.removeValue(forKey: number) else { return }
        log.debug("Connection ended", .number(Int(number)))
        if let name = session.name { hellos.ended(name, hasMet: session.other != nil, now: .now) }
        update()
        if let other = session.other, !session.files.isEmpty {
            // It may have broken off in the middle of a file, or just before.
            lastMoved = .now
            letGo(of: session) { [weak self] in self?.updateTransfers(with: other) }
            let tries = session.hasMoved ? 0 : failures[other, default: 0]
            failures[other] = session.hasMoved ? 0 : tries + 1
            return after(.seconds(5 << min(tries, 6))) { if $0.hasWork(other) { $0.updateTransfers() } }
        }
        letGo(of: session)
        guard let name = session.name, session.other == nil, !session.isSettled else { return }
        let tries = unknown[name, default: 0]
        unknown[name] = tries + 1
        after(.seconds(5 << min(tries, 4))) { nearby in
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
    private func updateTransfers(with other: OtherSide) {
        for (number, session) in sessions where session.other == other { add(on: number) { try session.connection.updateTransfers() } }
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

    /// Only the owner's devices share the list. With anybody else, the connection's files would wait while
    /// the keychain is read for nothing.
    private func exchangePeople(on number: UInt64, _ connection: NearbyConnection) {
        guard case .device = sessions[number]?.other else { return }
        add(on: number) { [storage] in try await storage.exchangePeople(on: connection) }
    }

    private func update() {
        var (devices, people) = (Set<Data>(), Set<Data>())
        for other in tried.values.compactMap({ $0 }) + sessions.values.compactMap(\.other) {
            switch other {
            case .device(let id): devices.insert(id)
            case .person(let id): people.insert(id)
            }
        }
        if devices != self.devices { self.devices = devices }
        if people != self.people { self.people = people }
    }

    private func knows(_ other: OtherSide, on number: UInt64) {
        sessions[number]?.other = other
        if case .person(let person) = other, sessions[number]?.name == nil { sessions[number]?.name = hellos.heard(from: person, now: .now) }
        if let name = sessions[number]?.name, name == hellos.current {
            // The next one waits for this.
            after(.seconds(5)) { nearby in
                guard let session = nearby.sessions[number], session.files.isEmpty, !nearby.hasWork(other) else {
                    return nearby.hellos.ended(name, hasMet: true, now: .now)
                }
                nearby.link?.close(number)
                nearby.ended(number)
            }
        }
        if let name = sessions[number]?.name {
            unknown[name] = nil
            // It can be gone from the network by now. Then nothing would take it out again.
            if names[name] != nil { tried[name] = other }
        }
        update()
    }

    func note(_ device: Data, isTooOldForPeople: Bool, forAny isTooOldForAny: Bool) {
        if tooOldForPeople.contains(device) != isTooOldForPeople { tooOldForPeople.formSymmetricDifference([device]) }
        if tooOldForAny.contains(device) != isTooOldForAny { tooOldForAny.formSymmetricDifference([device]) }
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
                knows(.device(device), on: number)
                note(device, isTooOldForPeople: session.connection.isOtherTooOldForPeople(), forAny: session.connection.isOtherTooOldForAny())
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
            case .peopleChanged: reload()
            case .readyWithPerson(let person):
                log.debug("Knows the person", .number(Int(number)), .person(person))
                knows(.person(person), on: number)
                add(on: number) { try session.connection.updateTransfers() }
            case .askTheirRelay(let person): askTheirRelay(person)
            case .askOwnRelay: askOwnRelay()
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

    /// Loads what was saved. When many people arrive at once, what they all changed is loaded together.
    private func reload() {
        guard !isLoading else { return loadsAgain = true }
        isLoading = true
        Task {
            repeat {
                loadsAgain = false
                await changed()
            } while loadsAgain
            isLoading = false
        }
    }

    private func note(_ connection: NearbyConnection, isConflict: Bool = false) {
        Task {
            do {
                if isConflict { try await storage.noteConflict(on: connection) } else { try await storage.noteContact(on: connection) }
                reload()
            } catch {
                log.error("Not noted", .error(error))
            }
        }
    }

    private var now: UInt64 { UInt64(Date.now.timeIntervalSince1970) }
}
