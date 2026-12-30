import Foundation
import Network

/// Does what a connection to a relay asks for: its requests, and carrying files. The rest is up to
/// whoever knows whose relay it is.
@MainActor
class RelayCarrier {
    let storage: any RelayStorage
    /// A file has moved on, or with nothing, the list of files changed.
    let moved: (FileProgress?) -> Void
    private let log: Log
    var connection: RelayConnection?
    private var requests: [UInt32: Task<Void, Never>] = [:]
    /// Those that the relay answers at once.
    private var quick: Set<UInt32> = []
    /// How many things go on here, such as putting a file together.
    var working = 0
    /// How many files or parts go or arrive now, or are put in their place.
    var moving = 0 { didSet { if moving < oldValue { lastMoved = .now } } }
    /// When one of those last ended, or broke off.
    private(set) var lastMoved: ContinuousClock.Instant?
    /// Whether files move without the system's help.
    var isMoving: Bool { moving > 0 }
    /// Whether something goes on that iOS can't finish while Bound is closed.
    var isBusy: Bool { working > 0 || !quick.isEmpty }
    /// Tells the relays apart where iOS keeps uploads. The owner's own has none.
    var mark: Data? { nil }

    init(storage: any RelayStorage, moved: @escaping (FileProgress?) -> Void, log: Log) {
        (self.storage, self.moved, self.log) = (storage, moved, log)
    }

    /// Ends the connection, and whatever it asked for.
    func end() {
        for request in requests.values { request.cancel() }
        // It can be busy with a file. Closing it lets another connection go on with that.
        if let connection { Task.detached { connection.close() } }
        (connection, requests, quick) = (nil, [:], [])
    }

    /// Whether each network that comes is only a cellular one. It says at once how things are.
    static func networks() -> AsyncStream<Bool> {
        AsyncStream { networks in
            let monitor = NWPathMonitor()
            monitor.pathUpdateHandler = { path in
                if path.status == .satisfied { networks.yield(path.usesInterfaceType(.cellular) || pretendsCellular) }
            }
            networks.onTermination = { _ in monitor.cancel() }
            monitor.start(queue: .main)
        }
    }

    /// A simulator has no cellular network, so tests say that there's one. Only in debug builds.
    nonisolated static var pretendsCellular: Bool {
        #if DEBUG
        ProcessInfo.processInfo.environment["BOUND_TEST_CELLULAR"] != nil
        #else
        false
        #endif
    }

    /// Signing and reading answers take a moment, so they stay off the main thread.
    func run(_ connection: RelayConnection, _ work: @escaping @Sendable () -> [RelayStep]) {
        whileBusy { [weak self] in
            let steps = await Task.detached { work() }.value
            self?.carryOut(steps, for: connection)
        }
    }

    func whileBusy(_ work: @escaping () async -> Void) {
        working += 1
        Task {
            await work()
            working -= 1
        }
    }

    final func carryOut(_ steps: [RelayStep], for connection: RelayConnection) {
        for step in steps where connection === self.connection { carryOut(step, for: connection) }
    }

    /// Does what's the same at every relay.
    func carryOut(_ step: RelayStep, for connection: RelayConnection) {
        switch step {
        case .ask(let request): send(request, for: connection)
        case .upload(let upload): send(upload, for: connection)
        case .download(let request, let start): receive(request, from: start, for: connection)
        case .handOver, .takeBack:
            #if os(iOS)
            bySystem(step)
            #endif
        case .stop(let number):
            requests.removeValue(forKey: number)?.cancel()
            quick.remove(number)
        case .progress(let transfer, let isSending, let bytes):
            moved(FileProgress(transfer: transfer, isSending: isSending, bytes: bytes))
        case .transfersChanged: moved(nil)
        case .openNoteKey(let keys, let context): whileBusy { [weak self] in await self?.open(keys, context, on: connection) }
        default: break
        }
    }

    /// If this device's key can't be used now, the note waits for the next connection.
    private func open(_ keys: [SealedNoteKey], _ context: Data, on connection: RelayConnection) async {
        do {
            carryOut(try await storage.openNoteKey(keys, context: context, on: connection), for: connection)
        } catch {
            log.error("Note not opened", .error(error))
        }
    }

    #if os(iOS)
    /// Hears from iOS about uploads to this relay. Returns the files that it's still busy with.
    func busyUploads() async -> [Data] {
        SystemUploads.shared.finished[mark] = { [weak self] transfer, part, status, body, left in
            guard let self, let connection else { return false }
            run(connection) { connection.systemFinished(transfer: transfer, part: part, status: status, body: body, left: UInt32(clamping: left)) }
            return true
        }
        return await SystemUploads.shared.transfers().uploads.filter { $0.place == mark }.map(\.transfer)
    }

    final func bySystem(_ step: RelayStep) {
        switch step {
        case .handOver(let transfer, let uploads, let notBefore, _):
            SystemUploads.shared.handOver(
                uploads, of: transfer, to: mark, notBefore: Date(timeIntervalSince1970: TimeInterval(notBefore)),
                allowsCellular: CellularRule.allows(transfer, size: uploads.map(\.bytes).reduce(0, +))
            )
        case .takeBack(let transfer): SystemUploads.shared.takeBack(transfer, from: mark)
        default: break
        }
    }
    #endif

    private func send(_ request: RelayRequest, for connection: RelayConnection) {
        if request.waits == 0 { quick.insert(request.number) }
        requests[request.number] = Task { [weak self, log] in
            let answer = await Self.answer(log) { try await RelayWeb.shared.send(request) }
            guard !Task.isCancelled, let self else { return }
            requests[request.number] = nil
            quick.remove(request.number)
            run(connection) {
                guard let answer else { return connection.failed(number: request.number) }
                return connection.answered(number: request.number, status: answer.status, body: answer.body)
            }
        }
    }

    /// Nothing if there's no answer.
    private static func answer<Answer>(_ log: Log, _ ask: () async throws -> Answer) async -> Answer? {
        do { return try await ask() } catch {
            if !Task.isCancelled { log.debug("No answer", .error(error)) }
            return nil
        }
    }

    private func send(_ upload: RelayUpload, for connection: RelayConnection) {
        moving += 1
        requests[upload.number] = Task { [weak self, log] in
            let answer = await Self.answer(log) {
                try await RelayWeb.shared.send(upload) { bytes in
                    Task { @MainActor in self?.run(connection) { connection.uploaded(number: upload.number, bytes: bytes) } }
                }
            }
            self?.moving -= 1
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
        moving += 1
        requests[request.number] = Task.detached { [weak self, log] in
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
        moving -= 1
        if connection === self.connection { requests[number] = nil }
        carryOut(steps, for: connection)
    }
}
