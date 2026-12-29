import Foundation
import UserNotifications

/// Owns the background sessions of this process. Each queueing gets its own session, because only
/// one process may use a session at a time and the app takes over after the extension ends.
final class Uploader: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    static let shared = Uploader()
    private let lock = NSLock()
    private var sessions: [String: URLSession] = [:]
    private var completions: [String: () -> Void] = [:]

    private func session(_ id: String) -> URLSession {
        lock.withLock {
            if let s = sessions[id] { return s }
            let c = URLSessionConfiguration.background(withIdentifier: id)
            c.sharedContainerIdentifier = appGroup
            c.sessionSendsLaunchEvents = true
            c.isDiscretionary = false
            c.timeoutIntervalForResource = 24 * 3600
            let s = URLSession(configuration: c, delegate: self, delegateQueue: nil)
            sessions[id] = s
            return s
        }
    }

    enum StartError: LocalizedError {
        case notSetUp
        var errorDescription: String? { "Open Bound Upload Test and enter the server and token first." }
    }

    /// Queues the missing parts that aren't queued already, or only the next one when sending one after another.
    func start(_ transfer: Transfer, delay: Int) async throws {
        guard let server = Settings.server, let token = Settings.token else { throw StartError.notSetUp }
        let active = await activity(transfer).parts
        var t = transfer
        let waiting = t.missing.filter { !active.contains($0) }
        let oneByOne = t.order == OrderChoice.oneByOne.rawValue
        let numbers = oneByOne ? (active.isEmpty ? Array(waiting.prefix(1)) : []) : waiting
        guard !numbers.isEmpty else { return }
        t.notBefore = delay > 0 ? .now.addingTimeInterval(Double(delay)) : nil
        let sessionID = "us.hauken.boundproto.\(Log.process).\(UUID().uuidString)"
        t.sessions.append(sessionID)
        try t.save()
        for n in numbers { queue(t, n, in: session(sessionID), server: server, token: token, notBefore: t.notBefore) }
        Log.add("queued", ["id": t.id, "tasks": "\(numbers.count)", "session": sessionID, "order": t.order,
                           "part_size": t.partChoice, "delay": "\(delay)"])
    }

    private func queue(_ t: Transfer, _ n: Int, in session: URLSession, server: URL, token: String, notBefore: Date? = nil) {
        t.setResult(n, nil)
        var r = URLRequest(url: server.appending(path: "v1/transfers/\(t.id)/parts/\(n)"))
        r.httpMethod = "PUT"
        r.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        r.setValue("\(t.partHashes.count)", forHTTPHeaderField: "Bound-Parts")
        r.setValue("\(t.size)", forHTTPHeaderField: "Bound-Size")
        r.setValue(t.partHashes[n - 1], forHTTPHeaderField: "Bound-Part-SHA256")
        let task = session.uploadTask(with: r, fromFile: t.partFile(n))
        task.taskDescription = "\(t.id)/\(n)"
        task.earliestBeginDate = notBefore
        task.resume()
    }

    /// Reconnects to sessions left by the extension or an earlier launch.
    func reconnect() {
        for t in Transfer.all() where !t.stored { t.sessions.forEach { _ = session($0) } }
    }

    struct Activity: Equatable {
        var parts: Set<Int> = []
        var sent: Int64 = 0
    }

    func activity(_ t: Transfer) async -> Activity {
        var active = Activity()
        for id in t.sessions {
            for task in await session(id).allTasks where task.state != .completed {
                if let n = Self.parse(task)?.part { active.parts.insert(n); active.sent += task.countOfBytesSent }
            }
        }
        return active
    }

    func cancel(_ t: Transfer) async {
        for id in t.sessions { for task in await session(id).allTasks { task.cancel() } }
        Log.add("cancelled", ["id": t.id])
    }

    func handleEvents(_ id: String, completion: @escaping () -> Void) {
        Log.add("launched_for_session", ["session": id])
        lock.withLock { completions[id] = completion }
        _ = session(id)
    }

    private static func parse(_ task: URLSessionTask) -> (id: String, part: Int)? {
        let pieces = task.taskDescription?.split(separator: "/") ?? []
        guard pieces.count == 2, let n = Int(pieces[1]) else { return nil }
        return (String(pieces[0]), n)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        guard let (id, n) = Self.parse(task), let t = Transfer.load(id) else { return }
        var fields = ["id": id, "part": "\(n)", "sent": "\(task.countOfBytesSent)"]
        let result: String
        if let error = error as NSError? {
            let reason = error.userInfo[NSURLErrorBackgroundTaskCancelledReasonKey] as? Int
            result = reason == NSURLErrorCancelledReasonUserForceQuitApplication ? "force-quit" : "error \(error.code)"
            fields["cancel_reason"] = reason.map(String.init)
        } else {
            result = (task.response as? HTTPURLResponse).map { "\($0.statusCode)" } ?? "no response"
        }
        fields["result"] = result
        t.setResult(n, result)
        Log.add("part_finished", fields)

        if t.stored {
            Log.add("stored", ["id": id, "seconds_until_app_knew": String(format: "%.1f", -t.created.timeIntervalSinceNow)])
            for n in 1...t.partHashes.count { try? FileManager.default.removeItem(at: t.partFile(n)) }
            notify(t)
        } else if t.order == OrderChoice.oneByOne.rawValue, Transfer.accepted(result),
                  let next = t.missing.first, let server = Settings.server, let token = Settings.token {
            queue(t, next, in: session, server: server, token: token)
            Log.add("queued_next", ["id": id, "part": "\(next)"])
        }
    }

    /// The times the system measured, which are right even when the app wasn't running.
    func urlSession(_ session: URLSession, task: URLSessionTask, didFinishCollecting metrics: URLSessionTaskMetrics) {
        guard let (id, n) = Self.parse(task) else { return }
        let last = metrics.transactionMetrics.last
        let style = Date.ISO8601FormatStyle.iso8601(timeZone: .gmt, includingFractionalSeconds: true)
        Log.add("part_measured", [
            "id": id, "part": "\(n)", "tries": "\(metrics.transactionMetrics.count)",
            "cellular": last.map { "\($0.isCellular)" } ?? "unknown",
            "protocol": last?.networkProtocolName ?? "unknown",
            "started": last?.requestStartDate?.ISO8601Format(style) ?? "unknown",
            "ended": last?.responseEndDate?.ISO8601Format(style) ?? "unknown"])
    }

    func urlSession(_ session: URLSession, taskIsWaitingForConnectivity task: URLSessionTask) {
        Log.add("waiting_for_network", ["task": task.taskDescription ?? ""])
    }

    /// Happens when the extension is still using the session. Forget it, so the next try starts afresh.
    func urlSession(_ session: URLSession, didBecomeInvalidWithError error: Error?) {
        guard let id = session.configuration.identifier else { return }
        lock.withLock { if sessions[id] === session { sessions[id] = nil } }
        Log.add("session_invalid", ["session": id, "error": (error as NSError?).map { "\($0.code)" } ?? "none"])
    }

    func urlSessionDidFinishEvents(forBackgroundURLSession session: URLSession) {
        guard let id = session.configuration.identifier else { return }
        let done = lock.withLock { completions.removeValue(forKey: id) }
        if let done { DispatchQueue.main.async(execute: done) }
    }

    private func notify(_ t: Transfer) {
        let c = UNMutableNotificationContent()
        let left = Transfer.all().filter { !$0.stored }.count
        c.title = left == 0 ? "Safe to turn off your phone" : "1 file stored"
        c.body = left == 0 ? "The test server has everything." : "\(left) more not stored yet. Keep your phone on."
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: t.id, content: c, trigger: nil))
    }

    /// What the server says, which is the only proof that a file is stored.
    func serverState(_ t: Transfer) async -> String {
        guard let server = Settings.server, let token = Settings.token else { return "not set up" }
        var r = URLRequest(url: server.appending(path: "v1/transfers/\(t.id)"), timeoutInterval: 15)
        r.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        do {
            let (data, response) = try await URLSession.shared.data(for: r)
            let code = (response as? HTTPURLResponse)?.statusCode ?? 0
            guard code == 200, let o = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                Log.add("server_state", ["id": t.id, "answer": "HTTP \(code)"])
                return code == 404 ? "no copy found. Test files are deleted after 24 hours." : "HTTP \(code)"
            }
            let answer = "\(o["state"] ?? "?"), \(o["received_parts"] ?? 0) of \(o["parts"] ?? 0) parts"
            Log.add("server_state", ["id": t.id, "answer": answer])
            return answer
        } catch {
            Log.add("server_state", ["id": t.id, "answer": "error \((error as NSError).code)"])
            return error.localizedDescription
        }
    }

    /// Deletes both copies. Keeps the local one if the server's couldn't be deleted.
    func delete(_ t: Transfer) async -> Bool {
        await cancel(t)
        guard let server = Settings.server, let token = Settings.token else { return false }
        var r = URLRequest(url: server.appending(path: "v1/transfers/\(t.id)"), timeoutInterval: 15)
        r.httpMethod = "DELETE"
        r.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        let code = ((try? await URLSession.shared.data(for: r))?.1 as? HTTPURLResponse)?.statusCode ?? 0
        let gone = (200..<300).contains(code) || code == 404
        Log.add("deleted", ["id": t.id, "server": "\(code)"])
        if gone { try? FileManager.default.removeItem(at: t.directory) }
        return gone
    }
}
