#if os(iOS)
import Foundation

private let log = Log("uploads")

/// Uploads that iOS carries on with while Bound is closed. Every part is a request of its own, and
/// its proof stays good, so nothing has to run here in between.
///
/// Each process makes its own session, as only one may use a session at a time. The app takes over
/// those of earlier launches and of the share sheet. The share sheet leaves the app's alone and only
/// reads which files they're for.
@MainActor
final class SystemUploads: NSObject {
    static let shared = SystemUploads()

    /// A part is done. Without a status there was no answer. The last number is how many parts of the
    /// same file are left.
    var finished: (_ transfer: Data, _ part: UInt64, _ status: UInt16?, _ body: Data, _ left: Int) -> Void = { _, _, _, _, _ in }
    /// How many bytes of a file still have to go.
    var moved: (_ transfer: Data, _ left: UInt64) -> Void = { _, _ in }
    /// iOS woke Bound to hear what happened. New uploads then start later, so that one which keeps
    /// failing can't use up the battery.
    var isWoken = false

    private var sessions: [String: URLSession] = [:]
    private var own: String?
    /// What's still to be sent of each part.
    private var busy: [Data: [UInt64: UInt64]] = [:] {
        didSet { if Set(busy.keys) != Set(oldValue.keys) { note() } }
    }
    /// What an earlier share sheet handed over, if the app hasn't run since.
    private lazy var earlier = Self.noted(true)
    private var bodies: [String: Data] = [:]
    private var waiting: [String: () -> Void] = [:]

    private static let namesKey = "uploads" + (profile.map { "-\($0)" } ?? "")
    private static let settings = UserDefaults(suiteName: appGroup)
    private let isInShareSheet = Bundle.main.bundleURL.pathExtension == "appex"
    private static func busyKey(_ inShareSheet: Bool) -> String { namesKey + (inShareSheet ? "-share" : "-app") }
    private static func noted(_ inShareSheet: Bool) -> [Data] {
        (settings?.stringArray(forKey: busyKey(inShareSheet)) ?? []).compactMap { Data(base64Encoded: $0) }
    }
    private static var names: [String] {
        get { settings?.stringArray(forKey: namesKey) ?? [] }
        set { settings?.set(newValue, forKey: namesKey) }
    }

    private func note() {
        let all = isInShareSheet ? Set(busy.keys).union(earlier) : Set(busy.keys)
        Self.settings?.set(all.map { $0.base64EncodedString() }, forKey: Self.busyKey(isInShareSheet))
    }

    /// The files that iOS is still busy with, from this launch or an earlier one.
    func transfers() async -> [Data] {
        if isInShareSheet { return Array(Set(busy.keys).union(earlier).union(Self.noted(false))) }
        for name in Self.names where name != own {
            let session = session(name)
            let tasks = await session.allTasks.filter { $0.state != .completed }
            for task in tasks { if let (transfer, part) = Self.read(task) { busy[transfer, default: [:]][part] = Self.left(of: task) } }
            // Nothing is left in it, so it needn't be looked at again.
            if tasks.isEmpty, waiting[name] == nil { forget(name) }
        }
        // From here on, the app keeps track of what the share sheet handed over.
        Self.settings?.removeObject(forKey: Self.busyKey(true))
        return Array(busy.keys)
    }

    func handOver(_ uploads: [RelayUpload], of transfer: Data, notBefore: Date, allowsCellular: Bool) {
        let name = own ?? "us.hauken.bound.uploads.\(UUID().uuidString)"
        if own == nil {
            own = name
            Self.names.append(name)
        }
        let session = session(name)
        let start = isWoken ? max(notBefore, .now + 600) : notBefore
        for upload in uploads {
            guard var request = try? RelayWeb.request("PUT", upload.url, timeout: 60) else { continue }
            request.setValue(upload.proof, forHTTPHeaderField: "Bound-Part")
            request.allowsCellularAccess = allowsCellular
            let task = session.uploadTask(with: request, fromFile: URL(filePath: upload.path))
            task.taskDescription = "\(transfer.base64EncodedString()) \(upload.part)"
            task.countOfBytesClientExpectsToSend = Int64(clamping: upload.bytes)
            if start > .now { task.earliestBeginDate = start }
            busy[transfer, default: [:]][upload.part] = upload.bytes
            task.resume()
        }
        log.debug("Handed over", .file(transfer), .number(uploads.count))
    }

    func takeBack(_ transfer: Data) {
        guard busy.removeValue(forKey: transfer) != nil else { return }
        log.debug("Taken back", .file(transfer))
        for session in sessions.values {
            session.getAllTasks { tasks in
                for task in tasks where Self.read(task)?.transfer == transfer { task.cancel() }
            }
        }
    }

    func takeBackAll() { for transfer in busy.keys { takeBack(transfer) } }

    /// iOS launched Bound because a session has news. Call `done` once that's dealt with.
    func woken(for name: String, done: @escaping () -> Void) {
        waiting[name] = done
        _ = session(name)
    }

    /// Everything was dealt with, so iOS may let Bound sleep again.
    func sleep() {
        let done = waiting.values
        waiting = [:]
        for done in done { done() }
    }

    private func session(_ name: String) -> URLSession {
        if let session = sessions[name] { return session }
        let settings = URLSessionConfiguration.background(withIdentifier: name)
        settings.sharedContainerIdentifier = appGroup
        settings.sessionSendsLaunchEvents = true
        settings.isDiscretionary = false
        // A file can wait this long for its device.
        settings.timeoutIntervalForResource = 30 * 86400
        // One after the other, so that an interruption costs at most one part.
        settings.httpMaximumConnectionsPerHost = 1
        settings.httpAdditionalHeaders = ["User-Agent": "Bound", "Accept-Language": "*"]
        settings.httpCookieAcceptPolicy = .never
        settings.httpShouldSetCookies = false
        settings.urlCache = nil
        settings.urlCredentialStorage = nil
        let session = URLSession(configuration: settings, delegate: self, delegateQueue: .main)
        sessions[name] = session
        return session
    }

    private func forget(_ name: String) {
        sessions.removeValue(forKey: name)?.finishTasksAndInvalidate()
        Self.names.removeAll { $0 == name }
    }

    private nonisolated static func read(_ task: URLSessionTask) -> (transfer: Data, part: UInt64)? {
        let words = task.taskDescription?.split(separator: " ") ?? []
        guard words.count == 2, let transfer = Data(base64Encoded: String(words[0])), let part = UInt64(words[1]) else { return nil }
        return (transfer, part)
    }

    private nonisolated static func left(of task: URLSessionTask) -> UInt64 {
        UInt64(clamping: max(task.countOfBytesClientExpectsToSend, 0) - task.countOfBytesSent)
    }

    private func isOver(_ task: String, transfer: Data, part: UInt64, status: UInt16?) {
        let body = bodies.removeValue(forKey: task) ?? Data()
        // One that was taken back, or that ended before this launch. The relay is asked about those.
        guard busy[transfer]?.removeValue(forKey: part) != nil else { return }
        let left = busy[transfer]?.count ?? 0
        if left == 0 { busy[transfer] = nil }
        finished(transfer, part, status, body, left)
    }
}

// The sessions call these on the main queue.
extension SystemUploads: URLSessionDataDelegate {
    nonisolated func urlSession(
        _ session: URLSession, task: URLSessionTask, didSendBodyData bytesSent: Int64, totalBytesSent: Int64, totalBytesExpectedToSend: Int64
    ) {
        guard let (transfer, part) = Self.read(task) else { return }
        let left = Self.left(of: task)
        MainActor.assumeIsolated {
            guard busy[transfer]?[part] != nil else { return }
            busy[transfer]?[part] = left
            moved(transfer, busy[transfer]?.values.reduce(0, +) ?? 0)
        }
    }

    nonisolated func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        guard let name = dataTask.taskDescription else { return }
        MainActor.assumeIsolated {
            // Its answers are a word or two.
            if bodies[name, default: Data()].count + data.count <= 1024 { bodies[name, default: Data()].append(data) }
        }
    }

    nonisolated func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) {
        guard let name = task.taskDescription, let (transfer, part) = Self.read(task) else { return }
        let status = error == nil ? (task.response as? HTTPURLResponse).flatMap { UInt16(exactly: $0.statusCode) } : nil
        if let error { log.debug("Part not sent", .file(transfer), .error(error)) }
        MainActor.assumeIsolated { isOver(name, transfer: transfer, part: part, status: status) }
    }

    /// The share sheet still has it. It's looked at again later.
    nonisolated func urlSession(_ session: URLSession, didBecomeInvalidWithError error: (any Error)?) {
        guard let name = session.configuration.identifier else { return }
        MainActor.assumeIsolated { if sessions[name] === session { sessions[name] = nil } }
    }
}
#endif
