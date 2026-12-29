import Foundation
import Network
import Observation
import OSLog
#if os(macOS)
import AppKit
#endif

private let log = Logger(subsystem: "us.hauken.bound", category: "relay")

/// What `RelayLink` needs from whatever keeps this device's data.
protocol RelayStorage: Sendable {
    /// Opens and saves the secrets, then saves the log.
    func save(_ connection: RelayConnection, secrets: [SealedOwnerSecret]) async throws
    func noteConflict(on connection: RelayConnection) async throws
    /// Saves the private halves first, so that nothing arrives that can't be opened.
    func publishPrekeys(_ secrets: [NewPrekeySecrets], on connection: RelayConnection) async throws -> [RelayStep]
    func transfers() async throws -> Transfers
}

/// Stays in touch with the owner's relay for as long as there is one.
@MainActor @Observable
final class RelayLink {
    enum Status { case connecting, online, offline, refused, wrongTime }

    struct Usage: Equatable {
        let used, allowed, largestFile: UInt64
    }

    /// The relay in use, without `https://`.
    private(set) var address: String?
    private(set) var status = Status.connecting
    /// Known once `askUsage` was answered.
    private(set) var usage: Usage?
    /// Files that the relay doesn't take.
    private(set) var notTaken: [Data: RelayRefusal] = [:]

    @ObservationIgnored private let storage: any RelayStorage
    /// Something was saved, so load it again.
    @ObservationIgnored private let changed: () async -> Void
    /// A file has moved on, or with nothing, the list of files changed.
    @ObservationIgnored private let moved: (FileProgress?) -> Void
    /// The devices that files can go to directly.
    @ObservationIgnored private let nearby: () -> Set<Data>
    @ObservationIgnored private var identity: Identity?
    @ObservationIgnored private var signer: (any DeviceSigner)?
    @ObservationIgnored private var connection: RelayConnection?
    /// Whether files may go now.
    @ObservationIgnored private var isReady = false
    @ObservationIgnored private var opening: Task<Void, Never>?
    @ObservationIgnored private var requests: [UInt32: Task<Void, Never>] = [:]
    @ObservationIgnored private var retry: Task<Void, Never>?
    @ObservationIgnored private var watch: Task<Void, Never>?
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
        guard address != nil else { return stop() }
        (self.identity, self.signer) = (identity, signer)
        failures = 0
        connect()
        watch = watch ?? Task { [weak self] in
            // It says at once how things are, and then each time that the network changes.
            for await path in NWPathMonitor() where path.status == .satisfied {
                guard let self else { return }
                if self.retry != nil { self.connect() }
            }
        }
    }

    /// Ends the connection. `address` stays, to be shown.
    func stop() {
        end()
        watch?.cancel()
        (watch, identity, signer) = (nil, nil, nil)
    }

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
            self.connection = connection
            run(connection) { connection.start() }
        } catch {
            // The owner decided that this device doesn't use it.
            status = .refused
        }
    }

    /// Other devices get a moment to be found first, as files go to them directly.
    private func connected() {
        (status, failures, notTaken) = (.online, 0, [:])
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
        (connection, retry, opening, requests, isReady) = (nil, nil, nil, [:], false)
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
            case .stopUpload(let number): requests.removeValue(forKey: number)?.cancel()
            case .progress(let transfer, let bytes): moved(FileProgress(transfer: transfer, isSending: true, bytes: bytes))
            case .notTaken(let transfer, let refusal):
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
            let answer = try? await RelayWeb.shared.send(request)
            guard !Task.isCancelled, let self else { return }
            requests[request.number] = nil
            run(connection) {
                guard let answer else { return connection.failed(number: request.number) }
                return connection.answered(number: request.number, status: answer.status, body: answer.body)
            }
        }
    }

    private func send(_ upload: RelayUpload, for connection: RelayConnection) {
        requests[upload.number] = Task { [weak self] in
            let answer = try? await RelayWeb.shared.send(upload) { bytes in
                Task { @MainActor in self?.run(connection) { connection.uploaded(number: upload.number, bytes: bytes) } }
            }
            guard !Task.isCancelled, let self else { return }
            requests[upload.number] = nil
            run(connection) {
                guard let answer else { return connection.failed(number: upload.number) }
                return connection.answered(number: upload.number, status: answer.status, body: answer.body)
            }
        }
    }

    private func publish(_ secrets: [NewPrekeySecrets], on connection: RelayConnection) async {
        do {
            carryOut(try await storage.publishPrekeys(secrets, on: connection), for: connection)
        } catch {
            log.error("Keys not saved: \(error.kind, privacy: .public)")
        }
    }

    private func save(_ secrets: [SealedOwnerSecret], from connection: RelayConnection) async {
        do {
            try await storage.save(connection, secrets: secrets)
            // This brings the new identity to `use`.
            await changed()
        } catch {
            log.error("Not saved: \(error.kind, privacy: .public)")
        }
        // Otherwise it's read again later.
        if connection === self.connection { ended(.offline) }
    }

    private func noteConflict(on connection: RelayConnection) async {
        let isKnown = identity?.conflict() != nil
        do {
            try await storage.noteConflict(on: connection)
        } catch {
            log.error("Conflict not saved: \(error.kind, privacy: .public)")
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
        log.notice("Ended: \(String(describing: problem), privacy: .public)")
        failures += 1
        switch problem {
        case .offline:
            // One lost connection is normal, for example while changing networks.
            if failures > 1 || status != .online { status = .offline }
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

    enum Failure: Error { case notHTTP, tooLarge }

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
        let (body, response) = try await session.upload(for: web, fromFile: URL(filePath: upload.path), delegate: UploadWatcher(progress: progress))
        guard let http = response as? HTTPURLResponse, let status = UInt16(exactly: http.statusCode) else { throw Failure.notHTTP }
        return Answer(status: status, body: body)
    }

    private static func request(_ method: String, _ url: String, timeout: TimeInterval) throws -> URLRequest {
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

/// Hears how much of an upload has gone, and follows no redirects either.
private final class UploadWatcher: NSObject, URLSessionTaskDelegate, Sendable {
    private let progress: @Sendable (UInt64) -> Void

    init(progress: @escaping @Sendable (UInt64) -> Void) { self.progress = progress }

    func urlSession(
        _ session: URLSession, task: URLSessionTask, didSendBodyData bytesSent: Int64, totalBytesSent: Int64, totalBytesExpectedToSend: Int64
    ) {
        progress(UInt64(clamping: totalBytesSent))
    }

    func urlSession(
        _ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest
    ) async -> URLRequest? { nil }
}
