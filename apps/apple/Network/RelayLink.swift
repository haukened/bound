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
    /// Returns nothing if this device doesn't receive files. Throws if its keys can't be used now. Over a
    /// cellular network, files above the owner's limit wait.
    func openFileKey(_ key: SealedFileKey, on connection: RelayConnection, isCellular: Bool) async throws -> [RelayStep]
    /// Moves a file that arrived to where the owner keeps them.
    func place(_ file: ArrivedFile, on connection: RelayConnection) async throws -> [RelayStep]
}

/// Stays in touch with the owner's relay for as long as there is one.
@MainActor @Observable
final class RelayLink {
    enum Status {
        case connecting, online, offline, refused, wrongTime
        /// The owner keeps this device away from the relay.
        case turnedOff
    }

    struct Usage: Equatable {
        let used, allowed, largestFile: UInt64
    }

    /// The relay in use, without `https://`.
    private(set) var address: String?
    private(set) var status = Status.connecting
    /// Known once `askUsage` was answered.
    private(set) var usage: Usage?
    /// Whether this device has only a cellular network now.
    private(set) var isCellular = false
    /// Files that the relay doesn't take.
    private(set) var notTaken: [Data: RelayRefusal] = [:]

    @ObservationIgnored private let storage: any RelayStorage
    /// Something was saved, so load it again.
    @ObservationIgnored private let changed: () async -> Void
    /// A file has moved on, or with nothing, the list of files changed.
    @ObservationIgnored private let moved: (FileProgress?) -> Void
    /// The devices that files can go to directly.
    @ObservationIgnored private let nearby: () -> Set<Data>
    /// This much of a file still has to go, and iOS sees to it.
    @ObservationIgnored var systemMoved: (_ transfer: Data, _ left: UInt64) -> Void = { _, _ in }
    @ObservationIgnored private var identity: Identity?
    @ObservationIgnored private var signer: (any DeviceSigner)?
    @ObservationIgnored private var connection: RelayConnection?
    /// Whether files may go now.
    @ObservationIgnored private var isReady = false
    /// Whether the connection is the last one to a relay that was removed.
    @ObservationIgnored private var isLeaving = false
    @ObservationIgnored private var opening: Task<Void, Never>?
    @ObservationIgnored private var requests: [UInt32: Task<Void, Never>] = [:]
    @ObservationIgnored private var retry: Task<Void, Never>?
    @ObservationIgnored private var watch: Task<Void, Never>?
    /// When the current connection began to work.
    @ObservationIgnored private var onlineSince: Date?
    /// How often in a row it couldn't be reached.
    @ObservationIgnored private var failures = 0

    init(
        storage: any RelayStorage, changed: @escaping () async -> Void, moved: @escaping (FileProgress?) -> Void = { _ in },
        nearby: @escaping () -> Set<Data> = { [] }
    ) {
        (self.storage, self.changed, self.moved, self.nearby) = (storage, changed, moved, nearby)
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
        if address != self.address { usage = nil }
        if address != self.address || self.identity == nil { status = .connecting }
        self.address = address
        guard address != nil else { return leave(for: identity, signer: signer) }
        guard identity.devices().first(where: \.isThisDevice)?.rules.usesRelay == true else {
            stop()
            return status = .turnedOff
        }
        isLeaving = false
        (self.identity, self.signer) = (identity, signer)
        failures = 0
        connect()
        watch = watch ?? Task { [weak self] in
            // It says at once how things are, and then each time that the network changes.
            for await path in NWPathMonitor() where path.status == .satisfied {
                guard let self else { return }
                let wasCellular = isCellular
                isCellular = path.usesInterfaceType(.cellular) || Self.pretendsCellular
                // Files may have waited for this, or may have to wait now.
                if self.retry != nil || isCellular != wasCellular { self.connect() }
            }
        }
    }

    /// A simulator has no cellular network, so tests say that there's one. Only in debug builds.
    private static var pretendsCellular: Bool {
        #if DEBUG
        ProcessInfo.processInfo.environment["BOUND_TEST_CELLULAR"] != nil
        #else
        false
        #endif
    }

    /// Tells the relay that it isn't used any more, so that the owner's other devices hear of it. If
    /// that fails, they still learn it when they're near.
    private func leave(for new: Identity, signer: any DeviceSigner) {
        guard let old = identity, old.relay() != nil else {
            if !isLeaving { stop() }
            return
        }
        stop()
        isLeaving = true
        opening = Task { [weak self] in
            guard let self, let transfers = try? await storage.transfers(), !Task.isCancelled,
                  let connection = try? RelayConnection.leave(before: old, identity: new, signer: signer, transfers: transfers)
            else { return }
            self.connection = connection
            run(connection) { connection.start() }
        }
    }

    /// Ends the connection. `address` stays, to be shown.
    func stop() {
        isLeaving = false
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
        do {
            let connection = try RelayConnection.open(identity: identity, signer: signer, transfers: transfers)
            #if os(iOS)
            connection.useSystemUploads(busyWith: await listenToSystem())
            guard !Task.isCancelled else { return }
            #endif
            self.connection = connection
            log.debug("Connecting")
            run(connection) { connection.start() }
        } catch {
            // The owner decided that this device doesn't use it.
            status = .refused
        }
    }

    #if os(iOS)
    /// Hands over whatever hasn't gone yet, before Bound leaves the screen. It needs no answer from the
    /// relay: iOS keeps trying.
    func handOver() async {
        guard let identity, let signer, !isLeaving, let transfers = try? await storage.transfers(),
              let connection = try? RelayConnection.open(identity: identity, signer: signer, transfers: transfers) else { return }
        connection.useSystemUploads(busyWith: await listenToSystem())
        let nearby = Array(nearby())
        let steps = await Task.detached { connection.updateTransfers(nearby: nearby) }.value
        for step in steps { carryOutBySystem(step) }
    }

    /// Sends a file that waited for Wi-Fi.
    func sendNow(_ transfer: Data) {
        CellularRule.makeException(for: transfer)
        SystemUploads.shared.takeBack(transfer)
        // It starts by asking what the relay already has.
        connect()
    }

    /// Gets a file that waited for Wi-Fi.
    func receiveNow(_ transfer: Data) {
        CellularRule.makeException(for: transfer)
        // A connection asks only once about each file.
        connect()
    }

    private func listenToSystem() async -> [Data] {
        SystemUploads.shared.finished = { [weak self] transfer, part, status, body, left in
            guard let self, let connection else { return }
            run(connection) { connection.systemFinished(transfer: transfer, part: part, status: status, body: body, left: UInt32(clamping: left)) }
        }
        SystemUploads.shared.moved = { [weak self] transfer, left in self?.systemMoved(transfer, left) }
        return await SystemUploads.shared.transfers()
    }

    /// The owner changed how much may go over a cellular network.
    func cellularChanged() {
        SystemUploads.shared.takeBackAll()
        connect()
    }

    private func carryOutBySystem(_ step: RelayStep) {
        switch step {
        case .handOver(let transfer, let uploads, let notBefore, _):
            SystemUploads.shared.handOver(
                uploads, of: transfer, notBefore: Date(timeIntervalSince1970: TimeInterval(notBefore)),
                allowsCellular: CellularRule.allows(transfer, size: uploads.map(\.bytes).reduce(0, +))
            )
        case .takeBack(let transfer): SystemUploads.shared.takeBack(transfer)
        default: break
        }
    }
    #endif

    /// Other devices get a moment to be found first, as files go to them directly.
    private func connected() {
        log.debug(isLeaving ? "Left" : "Connected")
        guard !isLeaving else { return stop() }
        (status, failures, notTaken, onlineSince) = (.online, 0, [:], .now)
        opening = Task { [weak self] in
            try? await Task.sleep(for: .seconds(2))
            guard !Task.isCancelled, let self else { return }
            isReady = true
            updateTransfers()
        }
    }

    private func end() {
        retry?.cancel()
        opening?.cancel()
        for request in requests.values { request.cancel() }
        // It can be busy with a file. Closing it lets another connection go on with that.
        if let connection { Task.detached { connection.close() } }
        (connection, retry, opening, requests, isReady, onlineSince) = (nil, nil, nil, [:], false, nil)
    }

    /// Signing and reading answers take a moment, so they stay off the main thread.
    private func run(_ connection: RelayConnection, _ work: @escaping @Sendable () -> [RelayStep]) {
        Task.detached { [weak self] in
            let steps = work()
            await self?.carryOut(steps, for: connection)
        }
    }

    private func carryOut(_ steps: [RelayStep], for connection: RelayConnection) {
        for step in steps where connection === self.connection {
            switch step {
            case .ask(let request): send(request, for: connection)
            case .save(let secrets): Task { await save(secrets, from: connection) }
            case .conflict: Task { await noteConflict(on: connection) }
            case .connected: connected()
            case .usage(let used, let allowed, let largestFile):
                usage = Usage(used: used, allowed: allowed, largestFile: largestFile)
            case .upload(let upload): send(upload, for: connection)
            case .download(let request, let start): receive(request, from: start, for: connection)
            case .handOver, .takeBack:
                #if os(iOS)
                carryOutBySystem(step)
                #endif
            // Nothing asks for these yet.
            case .handOverDownloads, .pushTokenSaved, .pushTokenDeleted, .noPush: break
            case .stop(let number): requests.removeValue(forKey: number)?.cancel()
            case .progress(let transfer, let isSending, let bytes):
                moved(FileProgress(transfer: transfer, isSending: isSending, bytes: bytes))
            case .openFileKey(let key): Task { await open(key, on: connection) }
            case .placeFile(let transfer, let path, let name):
                let file = ArrivedFile(transfer: transfer, path: path, name: name)
                Task { await place(file, on: connection) }
            case .notTaken(let transfer, let refusal):
                log.notice("Not taken", .file(transfer), .state(refusal))
                notTaken[transfer] = refusal
                askUsage()
            case .transfersChanged: moved(nil)
            case .savePrekeys(let secrets): Task { await publish(secrets, on: connection) }
            case .ended(let problem): ended(problem)
            }
        }
    }

    private func send(_ request: RelayRequest, for connection: RelayConnection) {
        requests[request.number] = Task { [weak self] in
            let answer = await Self.answer { try await RelayWeb.shared.send(request) }
            guard !Task.isCancelled, let self else { return }
            requests[request.number] = nil
            run(connection) {
                guard let answer else { return connection.failed(number: request.number) }
                return connection.answered(number: request.number, status: answer.status, body: answer.body)
            }
        }
    }

    /// Nothing if there's no answer.
    private static func answer<Answer>(_ ask: () async throws -> Answer) async -> Answer? {
        do { return try await ask() } catch {
            if !Task.isCancelled { log.debug("No answer", .error(error)) }
            return nil
        }
    }

    private func send(_ upload: RelayUpload, for connection: RelayConnection) {
        requests[upload.number] = Task { [weak self] in
            let answer = await Self.answer {
                try await RelayWeb.shared.send(upload) { bytes in
                    Task { @MainActor in self?.run(connection) { connection.uploaded(number: upload.number, bytes: bytes) } }
                }
            }
            guard !Task.isCancelled, let self else { return }
            requests[upload.number] = nil
            run(connection) {
                guard let answer else { return connection.failed(number: upload.number) }
                return connection.answered(number: upload.number, status: answer.status, body: answer.body)
            }
        }
    }

    /// Hands over a file as it comes, in order. What isn't written yet holds up the rest.
    private func receive(_ request: RelayRequest, from start: UInt64, for connection: RelayConnection) {
        requests[request.number] = Task.detached { [weak self] in
            var steps: [RelayStep]
            do {
                let answer = try await RelayWeb.shared.receive(request, from: start) { [weak self] bytes in
                    let steps = connection.arrived(number: request.number, bytes: bytes)
                    if !steps.isEmpty { await self?.carryOut(steps, for: connection) }
                }
                steps = connection.answered(number: request.number, status: answer.status, body: answer.body)
            } catch {
                if !Task.isCancelled { log.debug("Download broke off", .error(error)) }
                steps = Task.isCancelled ? [] : connection.failed(number: request.number)
            }
            await self?.received(request.number, steps, for: connection)
        }
    }

    private func received(_ number: UInt32, _ steps: [RelayStep], for connection: RelayConnection) {
        if connection === self.connection { requests[number] = nil }
        carryOut(steps, for: connection)
    }

    private func open(_ key: SealedFileKey, on connection: RelayConnection) async {
        do {
            carryOut(try await storage.openFileKey(key, on: connection, isCellular: isCellular), for: connection)
            // It may have been accepted only now that its size is known.
            if isCellular { updateTransfers() }
        } catch {
            // The Mac may be locked. The next connection asks for it again.
            log.error("Not opened", .error(error))
            if connection === self.connection, retry == nil { connectAgain(in: 60) }
        }
    }

    /// The connection can end meanwhile, but the file is still put in its place once.
    private func place(_ file: ArrivedFile, on connection: RelayConnection) async {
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
        guard !isLeaving else { return stop() }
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
        web.setValue(request.proof, forHTTPHeaderField: "Bound-Request")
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
        web.setValue(request.proof, forHTTPHeaderField: "Bound-Request")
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

    /// Tests run a relay on this computer, without a certificate. `BOUND_TEST_RELAY` says where, and
    /// only in debug builds.
    private static func place(of url: String) -> String {
        #if DEBUG
        if let test = ProcessInfo.processInfo.environment["BOUND_TEST_RELAY"], let path = url.dropFirst("https://".count).firstIndex(of: "/") {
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
