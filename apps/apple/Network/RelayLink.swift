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

    @ObservationIgnored private let storage: any RelayStorage
    /// Something was saved, so load it again.
    @ObservationIgnored private let changed: () async -> Void
    @ObservationIgnored private var identity: Identity?
    @ObservationIgnored private var signer: (any DeviceSigner)?
    @ObservationIgnored private var connection: RelayConnection?
    @ObservationIgnored private var requests: [UInt32: Task<Void, Never>] = [:]
    @ObservationIgnored private var retry: Task<Void, Never>?
    @ObservationIgnored private var watch: Task<Void, Never>?
    /// How often in a row it couldn't be reached.
    @ObservationIgnored private var failures = 0

    init(storage: any RelayStorage, changed: @escaping () async -> Void) {
        (self.storage, self.changed) = (storage, changed)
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

    private func connect() {
        guard let identity, let signer else { return }
        end()
        do {
            let connection = try RelayConnection.open(identity: identity, signer: signer)
            self.connection = connection
            run(connection) { connection.start() }
        } catch {
            // The owner decided that this device doesn't use it.
            status = .refused
        }
    }

    private func end() {
        retry?.cancel()
        for request in requests.values { request.cancel() }
        (connection, retry, requests) = (nil, nil, [:])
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
            case .connected: (status, failures) = (.online, 0)
            case .usage(let used, let allowed, let largestFile):
                usage = Usage(used: used, allowed: allowed, largestFile: largestFile)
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
        guard let url = URL(string: Self.place(of: request.url)) else { throw URLError(.badURL) }
        var web = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalAndRemoteCacheData, timeoutInterval: 30 + TimeInterval(request.waits))
        web.httpMethod = request.method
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
