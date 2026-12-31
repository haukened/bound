import CryptoKit
import Foundation
import Network
import Observation
import Synchronization
#if os(macOS)
import AppKit
#endif

private let log = Log("relay")

/// What `RelayLink` needs from whatever keeps this device's data.
protocol RelayStorage: Sendable {
    /// Opens and saves the secrets, then saves the log.
    func save(_ connection: RelayConnection, secrets: [SealedOwnerSecret]) async throws
    func noteConflict(on connection: RelayConnection) async throws
    /// Saves the private halves first, so that nothing arrives that can't be opened.
    func publishPrekeys(_ secrets: [NewPrekeySecrets], on connection: RelayConnection) async throws -> [RelayStep]
    func transfers() async throws -> Transfers
    /// Returns nothing if this device doesn't receive files. Throws if its keys can't be used now.
    func openFileKey(_ key: SealedFileKey, on connection: RelayConnection) async throws -> [RelayStep]
    /// Moves a file that arrived to where the owner keeps them.
    func place(_ file: ArrivedFile, on connection: RelayConnection) async throws -> [RelayStep]
    /// Opens what a person's device left, if one of the keys is for this device. Throws if its own key can't
    /// be used now.
    func openNoteKey(_ keys: [SealedNoteKey], context: Data, on connection: RelayConnection) async throws -> [RelayStep]
    /// When to tell each relay that the owner left, by `Farewell.mark`. Kept across restarts.
    @MainActor func farewells() -> [String: Date]
    @MainActor func keepFarewells(_ farewells: [String: Date])
}

/// Stays in touch with the owner's relay for as long as there is one.
@MainActor @Observable
final class RelayLink: RelayCarrier {
    enum Status {
        case connecting, online, offline, refused, wrongTime
        /// It doesn't know the identity any more. The owner deleted it on another device, or the operator did.
        case unknown
        /// The owner keeps this device away from the relay.
        case turnedOff
    }

    struct Usage: Equatable {
        let used, allowed, largestFile: UInt64
    }

    /// Whether files from people can get here through it.
    enum People { case welcome, relayTooOld, turnedOff }

    /// The relay in use, without `https://`.
    private(set) var address: String?
    private(set) var status = Status.connecting
    /// Known once `askUsage` was answered.
    private(set) var usage: Usage?
    /// Whether this device has only a cellular network now.
    private(set) var isCellular = false
    /// Whether the relay can tell this device about files while Bound is closed, once that's known.
    private(set) var hasPush: Bool?
    /// Files that the relay doesn't take.
    private(set) var notTaken: [Data: RelayRefusal] = [:]
    /// Whether the relay takes files for any of the owner's devices. `nil` until it has said so.
    var takesFilesForAny: Bool? { connection?.takesFilesForAny() }
    /// A file was already saved when the owner cancelled it.
    @ObservationIgnored var tooLate: () -> Void = {}
    private(set) var people = People.welcome

    /// Something was saved, so load it again.
    @ObservationIgnored private let changed: () async -> Void
    /// The devices that files can go to directly, and the people.
    @ObservationIgnored private let nearby: () -> Set<Data>
    /// iOS got the last part of a file while there was no connection.
    @ObservationIgnored var broughtWhileClosed: () -> Void = {}
    @ObservationIgnored private var identity: Identity?
    @ObservationIgnored private var signer: (any DeviceSigner)?
    /// Whether files may go now.
    @ObservationIgnored private var isReady = false
    /// The owner's identity as it is now, also without a relay.
    @ObservationIgnored private var owner: (identity: Identity, signer: any DeviceSigner)?
    /// The last connections to relays that the owner left, by their marks.
    @ObservationIgnored private var farewells: [String: Farewell] = [:]
    @ObservationIgnored private var nextFarewell: Task<Void, Never>?
    @ObservationIgnored private var opening: Task<Void, Never>?
    @ObservationIgnored private var retry: Task<Void, Never>?
    @ObservationIgnored private var watch: Task<Void, Never>?
    /// When the current connection began to work.
    @ObservationIgnored private var onlineSince: Date?
    #if os(iOS)
    /// What Apple gave the app for the relay, or `nil` if the owner wants no notifications. Not set
    /// before that's known.
    @ObservationIgnored private var pushToken: Data??
    #endif
    /// How often in a row it couldn't be reached.
    @ObservationIgnored private var failures = 0
    /// Whether this connection's relay has said that it can't have files from people.
    @ObservationIgnored private var hasRefusedPeople = false

    init(
        storage: any RelayStorage, changed: @escaping () async -> Void, moved: @escaping (FileProgress?) -> Void = { _ in },
        nearby: @escaping () -> Set<Data> = { [] }
    ) {
        (self.changed, self.nearby) = (changed, nearby)
        super.init(storage: storage, moved: moved, log: log)
        #if os(macOS)
        // Whatever was open before the Mac slept is of no use now.
        NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.didWakeNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.connect() }
        }
        #endif
    }

    /// Connects to the identity's relay, if it has one. Call again whenever the identity changed.
    func use(_ identity: Identity, signer: any DeviceSigner) {
        let address = identity.relay()
        if address != self.address { (usage, hasPush, people) = (nil, nil, .welcome) }
        if address != self.address || self.identity == nil { status = .connecting }
        self.address = address
        guard identity.devices().first(where: \.isThisDevice)?.rules.usesRelay == true else {
            stop()
            return status = .turnedOff
        }
        owner = (identity, signer)
        sayFarewells()
        guard address != nil else { return rest() }
        // Only people changed, or nothing did.
        if self.identity?.version() == identity.version(), connection != nil { return updateTransfers() }
        (self.identity, self.signer) = (identity, signer)
        failures = 0
        connect()
        watch = watch ?? Task { [weak self] in
            for await isCellular in Self.networks() {
                guard let self else { return }
                self.isCellular = isCellular
                if self.retry != nil { self.connect() }
            }
        }
    }

    /// Tells each relay that the owner left which one is used now, or that there's none, once. The owner's
    /// other devices and people read it there. If that fails, they can still learn it when they're near.
    private func sayFarewells() {
        guard let (identity, signer) = owner else { return }
        let left = Dictionary(identity.relaysLeft(now: UInt64(Date.now.timeIntervalSince1970)).map { (Farewell.mark($0, identity), $0) }) { $1 }
        for (mark, farewell) in farewells where left[mark] == nil {
            farewell.end()
            farewells[mark] = nil
        }
        // One that's used again, and then left again, has to be told again.
        let before = storage.farewells()
        var due = before.filter { left[$0.key] != nil }
        for (mark, old) in left where farewells[mark] == nil && due[mark, default: .distantPast] <= .now {
            // Bound may be closed before it's done.
            due[mark] = .now + Farewell.pause
            let farewell = Farewell(storage: storage) { [weak self] next, hasChanged in self?.said(mark, next, hasChanged) }
            farewells[mark] = farewell
            farewell.open(before: old, identity: identity, signer: signer)
        }
        if due != before { storage.keepFarewells(due) }
        nextFarewell?.cancel()
        guard let next = due.filter({ farewells[$0.key] == nil }).values.min(), next < .distantFuture else { return nextFarewell = nil }
        nextFarewell = Task { [weak self] in
            // Not all devices at the same moment.
            try? await Task.sleep(for: .seconds(max(0, next.timeIntervalSinceNow) + .random(in: 1...60)), clock: .continuous)
            if !Task.isCancelled { self?.sayFarewells() }
        }
    }

    private func said(_ mark: String, _ next: Date, _ hasChanged: Bool) {
        farewells[mark] = nil
        storage.keepFarewells(storage.farewells().merging([mark: next]) { $1 })
        // This brings the new identity to `use`.
        if hasChanged { Task { await changed() } } else { sayFarewells() }
    }

    /// Also while a relay hears that it was left.
    override var isBusy: Bool { super.isBusy || !farewells.isEmpty }

    /// Ends every connection. `address` stays, to be shown.
    func stop() {
        rest()
        for farewell in farewells.values { farewell.end() }
        nextFarewell?.cancel()
        (farewells, nextFarewell, owner) = ([:], nil, nil)
    }

    /// Ends the connection to the relay in use.
    private func rest() {
        end()
        watch?.cancel()
        (watch, identity, signer) = (nil, nil, nil)
    }

    /// Whether any file that waited at the relay has been opened by now, or there's no relay.
    var hasCheckedInbox: Bool { address == nil || onlineSince.map { $0 < .now - 600 } == true }

    /// Whether it had time to ask about every file, or can't be reached.
    var hasSettled: Bool { address == nil || status != .connecting && (onlineSince.map { $0 < .now - 4 } ?? true) }

    /// Finds out how much of the relay is in use.
    func askUsage() {
        guard let connection else { return }
        run(connection) { connection.askUsage() }
    }

    /// The owner sent or stopped something, or another device came near or went.
    func updateTransfers() {
        guard let connection, isReady else { return }
        let nearby = Array(nearby())
        run(connection) { connection.updateTransfers(nearby: nearby) }
    }

    private func connect() {
        guard identity != nil else { return }
        end()
        opening = Task { [weak self] in await self?.open() }
    }

    private func open() async {
        guard let identity, let signer, let transfers = try? await storage.transfers(), !Task.isCancelled else { return }
        working += 1
        defer { working -= 1 }
        hasRefusedPeople = false
        do {
            let connection = try RelayConnection.open(identity: identity, signer: signer, transfers: transfers)
            #if os(iOS)
            listenToDownloads()
            connection.useSystemUploads(busyWith: await busyUploads())
            connection.useSystemDownloads(busyWith: await SystemUploads.shared.transfers().downloads)
            guard !Task.isCancelled else { return }
            self.connection = connection
            if SystemUploads.shared.isLeftToNotice, retry == nil { connectAgain(in: 75) }
            if (try? transfers.list(identity: identity, now: UInt64(Date.now.timeIntervalSince1970)))?.contains(where: { !$0.isSending && $0.status == .accepted }) == true {
                await putTogether(on: connection)
                guard !Task.isCancelled else { return }
            }
            #else
            self.connection = connection
            #endif
            log.debug("Connecting")
            run(connection) { connection.start() }
        } catch {
            // The owner decided that this device doesn't use it.
            status = .refused
        }
    }

    #if os(iOS)
    /// Has the relay reach this iPhone through Apple, or with nothing, no longer.
    func notify(with token: Data?) {
        guard pushToken != .some(token) else { return }
        pushToken = .some(token)
        if token == nil { hasPush = nil }
        if onlineSince != nil { sayHowToNotify() }
    }

    private func sayHowToNotify() {
        guard let connection, let address, let pushToken else { return }
        if let token = pushToken {
            // Without hearing it again, a relay that was updated wouldn't push about files for any device.
            if PushRecord.isFresh(token, at: address, takesAny: takesFilesForAny == true) { return hasPush = true }
            // Before it goes, as the relay can have it even if its answer never comes.
            PushRecord.note(token, at: address, isSaved: false, takesAny: false)
            run(connection) { (try? connection.savePushToken(token: token)) ?? [] }
        } else if PushRecord.isThere {
            run(connection) { connection.deletePushToken() }
        }
    }

    /// Has the relay forget how to reach this iPhone, if it can be asked now.
    func stopNotifying() async {
        guard PushRecord.isThere, onlineSince != nil, let connection else { return }
        let token = pushToken
        pushToken = nil
        defer { pushToken = token }
        run(connection) { connection.deletePushToken() }
        for _ in 0..<20 where PushRecord.isThere { try? await Task.sleep(for: .milliseconds(250)) }
    }

    private func pushAnswered(_ step: RelayStep) {
        switch step {
        case .pushTokenSaved:
            // The owner may have turned notifications off meanwhile.
            guard let token = pushToken ?? nil, let address else { return sayHowToNotify() }
            hasPush = true
            PushRecord.note(token, at: address, isSaved: true, takesAny: takesFilesForAny == true)
        case .noPush:
            hasPush = pushToken ?? nil == nil ? nil : false
            PushRecord.forget()
        default:
            PushRecord.forget()
            sayHowToNotify()
        }
    }

    /// Hands over whatever hasn't gone yet, before Bound leaves the screen. It needs no answer from the
    /// relay: iOS keeps trying.
    func handOver() async {
        guard let identity, let signer, let transfers = try? await storage.transfers(),
              let connection = try? RelayConnection.open(identity: identity, signer: signer, transfers: transfers) else { return }
        connection.useSystemUploads(busyWith: await busyUploads())
        let nearby = Array(nearby())
        let steps = await Task.detached { connection.updateTransfers(nearby: nearby) }.value
        for step in steps { bySystem(step) }
    }

    /// Puts together what iOS has brought. That needs no relay, which may be out of reach.
    private func putTogether(on connection: RelayConnection) async {
        let nearby = Array(nearby())
        var steps = await Task.detached { connection.updateTransfers(nearby: nearby) }.value
        while !steps.isEmpty {
            switch steps.removeFirst() {
            case .openFileKey(let key):
                do { steps += try await storage.openFileKey(key, on: connection) } catch { log.error("Not opened", .error(error)) }
            case .placeFile(let transfer, let path, let name):
                do { steps += try await storage.place(ArrivedFile(transfer: transfer, path: path, name: name), on: connection) } catch {
                    log.error("Not placed", .error(error))
                }
                moved(nil)
            case let step: carryOut([step], for: connection)
            }
        }
    }

    /// The rules for cellular networks changed, or there's an exception. It starts by asking what the relay
    /// already has.
    func goOnNow() { connect() }

    /// The owner opened Bound, maybe while iOS still had it awake.
    func opened() {
        if SystemUploads.shared.opened() { connect() }
    }

    private func listenToDownloads() {
        SystemUploads.shared.downloaded = { [weak self] transfer, part, status, left in
            guard let self else { return }
            guard let connection else { return left == 0 ? broughtWhileClosed() : () }
            run(connection) { connection.systemDownloaded(transfer: transfer, part: part, status: status, left: UInt32(clamping: left)) }
        }
    }

    private func handOver(_ downloads: [RelayDownload], of transfer: Data, space: UInt64, for connection: RelayConnection) async {
        if let free = freeSpace(), free < space {
            log.notice("Too little space", .file(transfer))
            return run(connection) { connection.noSpaceFor(transfer: transfer) }
        }
        // The limit is for the whole file, however little is missing.
        let file = try? await storage.transfers().received(id: transfer)
        guard connection === self.connection else { return }
        SystemUploads.shared.handOver(downloads, of: transfer, allowsCellular: CellularRule.allows(transfer, size: file?.size ?? .max))
    }
    #endif

    /// Other devices get a moment to be found first, as files go to them directly.
    private func connected() {
        log.debug("Connected")
        #if os(iOS)
        if SystemUploads.shared.takeBackDelayed(from: mark) { return connect() }
        #endif
        (status, failures, notTaken, onlineSince) = (.online, 0, [:], .now)
        // It may have been updated, and take what it didn't before.
        moved(nil)
        #if os(iOS)
        sayHowToNotify()
        #endif
        opening = Task { [weak self] in
            try? await Task.sleep(for: .seconds(2))
            guard !Task.isCancelled, let self else { return }
            isReady = true
            if !hasRefusedPeople { people = .welcome }
            updateTransfers()
        }
    }

    override func end() {
        retry?.cancel()
        opening?.cancel()
        super.end()
        (retry, opening, isReady, onlineSince) = (nil, nil, false, nil)
    }

    override func carryOut(_ step: RelayStep, for connection: RelayConnection) {
        switch step {
        case .save(let secrets): Task { await save(secrets, from: connection) }
        case .conflict: Task { await noteConflict(on: connection) }
        case .connected: connected()
        case .usage(let used, let allowed, let largestFile):
            usage = Usage(used: used, allowed: allowed, largestFile: largestFile)
        case .handOverDownloads(let transfer, let downloads, _, let space):
            #if os(iOS)
            whileBusy { [weak self] in await self?.handOver(downloads, of: transfer, space: space, for: connection) }
            #else
            break
            #endif
        case .pushTokenSaved, .pushTokenDeleted, .noPush:
            #if os(iOS)
            pushAnswered(step)
            #else
            break
            #endif
        case .peopleChanged: Task { await changed() }
        case .relayTooOld: (people, hasRefusedPeople) = (.relayTooOld, true)
        case .peopleOff: (people, hasRefusedPeople) = (.turnedOff, true)
        case .openFileKey(let key): whileBusy { [weak self] in await self?.open(key, on: connection) }
        case .placeFile(let transfer, let path, let name):
            let file = ArrivedFile(transfer: transfer, path: path, name: name)
            whileBusy { [weak self] in await self?.place(file, on: connection) }
        case .notTaken(let transfer, let refusal):
            log.notice("Not taken", .file(transfer), .state(refusal))
            notTaken[transfer] = refusal
            // The list says so of files for any device.
            moved(nil)
            askUsage()
        case .savePrekeys(let secrets): Task { await publish(secrets, on: connection) }
        case .ended(let problem): ended(problem)
        // A device had it before the owner cancelled.
        case .tooLate: tooLate()
        // Only other people's relays say this.
        case .done: break
        case .ask, .upload, .download, .handOver, .takeBack, .stop, .progress, .transfersChanged, .openNoteKey: super.carryOut(step, for: connection)
        }
    }

    private func open(_ key: SealedFileKey, on connection: RelayConnection) async {
        do {
            carryOut(try await storage.openFileKey(key, on: connection), for: connection)
        } catch {
            // The Mac may be locked. The next connection asks for it again.
            log.error("Not opened", .error(error))
            if connection === self.connection, retry == nil { connectAgain(in: 60) }
        }
    }

    /// The connection can end meanwhile, but the file is still put in its place once.
    private func place(_ file: ArrivedFile, on connection: RelayConnection) async {
        moving += 1
        defer { moving -= 1 }
        do {
            carryOut(try await storage.place(file, on: connection), for: connection)
        } catch {
            log.error("Not placed", .error(error))
        }
        moved(nil)
    }

    private func publish(_ secrets: [NewPrekeySecrets], on connection: RelayConnection) async {
        do {
            carryOut(try await storage.publishPrekeys(secrets, on: connection), for: connection)
        } catch {
            log.error("Keys not saved", .error(error))
        }
    }

    private func save(_ secrets: [SealedOwnerSecret], from connection: RelayConnection) async {
        do {
            try await storage.save(connection, secrets: secrets)
            // This brings the new identity to `use`.
            await changed()
        } catch {
            log.error("Not saved", .error(error))
        }
        // Otherwise it's read again later.
        if connection === self.connection { ended(.offline) }
    }

    private func noteConflict(on connection: RelayConnection) async {
        let isKnown = identity?.conflict() != nil
        do {
            try await storage.noteConflict(on: connection)
        } catch {
            log.error("Conflict not saved", .error(error))
        }
        if !isKnown { await changed() }
        guard connection === self.connection else { return }
        // Nothing more to do until the owner has settled it, here or on another device.
        status = .online
        end()
        connectAgain(in: 60)
    }

    private func ended(_ problem: RelayProblem) {
        end()
        log.notice("Ended", .state(problem))
        failures += 1
        switch problem {
        case .offline:
            // One lost connection is normal, for example while changing networks.
            if failures > 1 || status != .online { status = .offline }
            #if os(iOS)
            Task { await handOver() }
            #endif
            connectAgain(in: min(60, 2.5 * pow(2, Double(min(failures, 6)))))
        case .wrongTime:
            status = .wrongTime
            connectAgain(in: 60)
        case .refused, .codeUsed:
            status = .refused
            connectAgain(in: 600)
        case .unknown:
            status = .unknown
            #if os(iOS)
            // It has to be told again if the owner is let in once more.
            PushRecord.forget()
            #endif
            connectAgain(in: 600)
        case .damaged:
            status = .offline
            connectAgain(in: 600)
        }
    }

    private func connectAgain(in seconds: Double) {
        log.debug("Next try, in seconds", .number(Int(seconds)))
        retry = Task { [weak self] in
            // Not all devices at the same moment.
            try? await Task.sleep(for: .seconds(seconds * .random(in: 0.8...1.2)))
            guard !Task.isCancelled else { return }
            self?.connect()
        }
    }
}

/// The last connection to a relay that the owner left.
@MainActor
final class Farewell: RelayCarrier {
    /// How long to leave a relay alone that couldn't be told.
    static let pause: TimeInterval = 600

    /// Says when to try again, `distantFuture` if it's done, and whether something was saved.
    private let tell: (_ next: Date, _ hasChanged: Bool) -> Void
    private var isOver = false
    private var relay: String?

    init(storage: any RelayStorage, tell: @escaping (_ next: Date, _ hasChanged: Bool) -> Void) {
        self.tell = tell
        super.init(storage: storage, moved: { _ in }, log: log)
    }

    /// Stands for the relay that was left and the one that's used instead, without naming them.
    static func mark(_ old: Identity, _ new: Identity) -> String {
        let relays = [old, new].map { $0.relay() ?? "" }.joined(separator: "\n")
        return Data(SHA256.hash(data: new.id() + Data(relays.utf8))).base64EncodedString()
    }

    func open(before old: Identity, identity: Identity, signer: any DeviceSigner) {
        relay = old.relay()
        whileBusy { [weak self] in
            guard let self else { return }
            do {
                let transfers = try await storage.transfers()
                guard !isOver else { return }
                let connection = try RelayConnection.leave(before: old, identity: identity, signer: signer, transfers: transfers)
                self.connection = connection
                run(connection) { connection.start() }
            } catch {
                log.error("Not left", .error(error))
                finish(.now + Self.pause)
            }
        }
    }

    override func end() {
        isOver = true
        super.end()
    }

    private func finish(_ next: Date, hasChanged: Bool = false) {
        guard !isOver else { return }
        end()
        tell(next, hasChanged)
    }

    override func carryOut(_ step: RelayStep, for connection: RelayConnection) {
        switch step {
        case .connected:
            log.debug("Left")
            #if os(iOS)
            // It may still know how to reach this iPhone.
            if let relay { PushRecord.doubt(at: relay) }
            run(connection) { connection.deletePushToken() }
            #else
            finish(.distantFuture)
            #endif
        #if os(iOS)
        case .pushTokenDeleted:
            if let relay { PushRecord.forget(at: relay) }
            finish(.distantFuture)
        #endif
        // Then nobody can read it there.
        case .ended(.unknown): finish(.distantFuture)
        case .ended(let problem):
            log.notice("Not left", .state(problem))
            finish(.now + Self.pause)
        // It knew more about the owner's devices than this one does. It's told once that's loaded.
        case .save(let secrets):
            Task { await save(next: .now) { [storage] in try await storage.save(connection, secrets: secrets) } }
        case .conflict: Task { await save(next: .now + Self.pause) { [storage] in try await storage.noteConflict(on: connection) } }
        default: super.carryOut(step, for: connection)
        }
    }

    private func save(next: Date, _ act: () async throws -> Void) async {
        do {
            try await act()
            finish(next, hasChanged: true)
        } catch {
            log.error("Not saved", .error(error))
            finish(.now + Self.pause)
        }
    }
}

/// Carries requests to a relay, and nothing the relay didn't ask to know.
final class RelayWeb: NSObject, URLSessionTaskDelegate, Sendable {
    struct Answer: Sendable {
        let status: UInt16
        let body: Data
    }

    enum Failure: Error { case notHTTP, tooLarge, wrongPart }

    static let shared = RelayWeb()
    /// More than any answer takes, apart from files.
    private static let largestAnswer = 2 << 20

    private let session: URLSession

    private override init() {
        let settings = URLSessionConfiguration.ephemeral
        settings.urlCache = nil
        settings.httpCookieAcceptPolicy = .never
        settings.httpShouldSetCookies = false
        settings.urlCredentialStorage = nil
        // Otherwise it would name the system's version and the owner's languages.
        settings.httpAdditionalHeaders = ["User-Agent": "Bound", "Accept-Language": "*"]
        session = URLSession(configuration: settings)
    }

    func send(_ request: RelayRequest) async throws -> Answer {
        var web = try Self.request(request.method, request.url, timeout: 30 + TimeInterval(request.waits))
        web.setValue(request.proof, forHTTPHeaderField: request.header)
        if !request.body.isEmpty { web.httpBody = request.body }
        let (bytes, response) = try await session.bytes(for: web, delegate: self)
        guard let http = response as? HTTPURLResponse, let status = UInt16(exactly: http.statusCode) else { throw Failure.notHTTP }
        guard http.expectedContentLength <= Self.largestAnswer else { throw Failure.tooLarge }
        var body = Data()
        for try await byte in bytes {
            guard body.count < Self.largestAnswer else { throw Failure.tooLarge }
            body.append(byte)
        }
        return Answer(status: status, body: body)
    }

    /// Sends a part from its file. `progress` hears how much has gone.
    func send(_ upload: RelayUpload, progress: @escaping @Sendable (UInt64) -> Void) async throws -> Answer {
        // The time counts from the last byte that went. The relay then puts everything on its disk.
        var web = try Self.request("PUT", upload.url, timeout: 60)
        web.setValue(upload.proof, forHTTPHeaderField: "Bound-Part")
        let watcher = Watcher(progress: progress)
        return try await carry(session.uploadTask(with: web, fromFile: URL(filePath: upload.path)), watcher) { _, _ in false }
    }

    /// Gets a file from byte `start` on. `take` gets it in pieces, one after the other. The answer's
    /// body is empty, unless the relay refused.
    func receive(_ request: RelayRequest, from start: UInt64, take: @Sendable (Data) async -> Void) async throws -> Answer {
        var web = try Self.request(request.method, request.url, timeout: 60)
        web.setValue(request.proof, forHTTPHeaderField: request.header)
        // Otherwise it could come compressed, and byte numbers would mean something else.
        web.setValue("identity", forHTTPHeaderField: "Accept-Encoding")
        if start > 0 { web.setValue("bytes=\(start)-", forHTTPHeaderField: "Range") }
        return try await carry(session.dataTask(with: web), Watcher()) { status, bytes in
            switch status {
            case 200 where start == 0, 206 where start > 0: await take(bytes)
            case 200, 206: throw Failure.wrongPart
            default: return false
            }
            return true
        }
    }

    /// Does a task to its end. `take` gets what arrives, and says whether that was a file. The rest is
    /// the answer, which can't be long.
    private func carry(
        _ task: URLSessionTask, _ watcher: Watcher, take: @Sendable (UInt16, Data) async throws -> Bool
    ) async throws -> Answer {
        task.delegate = watcher
        return try await withTaskCancellationHandler {
            task.resume()
            // Whatever ends this early ends the task too.
            defer { task.cancel() }
            var body = Data()
            for try await bytes in watcher.pieces {
                guard let status = watcher.status else { throw Failure.notHTTP }
                if try await !take(status, bytes) {
                    body.append(bytes)
                    guard body.count < Self.largestAnswer else { throw Failure.tooLarge }
                }
                watcher.took(bytes.count, of: task)
            }
            try Task.checkCancellation()
            guard let status = watcher.status else { throw Failure.notHTTP }
            return Answer(status: status, body: body)
        } onCancel: {
            task.cancel()
        }
    }

    static func request(_ method: String, _ url: String, timeout: TimeInterval) throws -> URLRequest {
        guard let url = URL(string: place(of: url)) else { throw URLError(.badURL) }
        var web = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalAndRemoteCacheData, timeoutInterval: timeout)
        web.httpMethod = method
        return web
    }

    /// The proof is only for the relay the owner chose.
    func urlSession(
        _ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest
    ) async -> URLRequest? { nil }

    /// Tests run relays on this computer, without a certificate. `BOUND_TEST_RELAY` says where, and
    /// `BOUND_TEST_THEIR_RELAY` where another person's is. Only in debug builds.
    private static func place(of url: String) -> String {
        #if DEBUG
        let isTheirs = url.hasPrefix("https://theirs.example/")
        if let test = testRelay(isTheirs ? "BOUND_TEST_THEIR_RELAY" : "BOUND_TEST_RELAY"), let path = url.dropFirst("https://".count).firstIndex(of: "/") {
            return test + url[path...]
        }
        #endif
        return url
    }
}

/// Hears how much of an upload has gone. Passes on what arrives, and has the relay wait while that's
/// more than can be written. Follows no redirects.
private final class Watcher: NSObject, URLSessionDataDelegate, Sendable {
    let pieces: AsyncThrowingStream<Data, any Error>
    var status: UInt16? { state.withLock { $0.status } }

    private struct State {
        var status: UInt16?
        /// Bytes that arrived but weren't taken yet.
        var waiting = 0
        var isHeld = false
    }
    private static let most = 8 << 20
    private let state = Mutex(State())
    private let arriving: AsyncThrowingStream<Data, any Error>.Continuation

    private let progress: @Sendable (UInt64) -> Void

    init(progress: @escaping @Sendable (UInt64) -> Void = { _ in }) {
        self.progress = progress
        (pieces, arriving) = AsyncThrowingStream.makeStream()
    }

    func urlSession(
        _ session: URLSession, task: URLSessionTask, didSendBodyData bytesSent: Int64, totalBytesSent: Int64, totalBytesExpectedToSend: Int64
    ) {
        progress(UInt64(clamping: totalBytesSent))
    }

    func took(_ count: Int, of task: URLSessionTask) {
        state.withLock { state in
            state.waiting -= count
            guard state.isHeld, state.waiting < Self.most / 4 else { return }
            state.isHeld = false
            task.resume()
        }
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse) async -> URLSession.ResponseDisposition {
        let status = (response as? HTTPURLResponse).flatMap { UInt16(exactly: $0.statusCode) }
        state.withLock { $0.status = status }
        return status == nil ? .cancel : .allow
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        state.withLock { state in
            state.waiting += data.count
            if !state.isHeld, state.waiting > Self.most {
                state.isHeld = true
                dataTask.suspend()
            }
        }
        arriving.yield(data)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) { arriving.finish(throwing: error) }

    func urlSession(
        _ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest
    ) async -> URLRequest? { nil }
}
