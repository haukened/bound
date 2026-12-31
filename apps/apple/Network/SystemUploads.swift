#if os(iOS)
import Foundation

private let log = Log("system")

/// Uploads and downloads that iOS carries on with while Bound is closed. Every part is a request of its
/// own, and its proof stays good, so nothing has to run here in between.
///
/// Each process makes its own sessions, as only one may use a session at a time. The app takes over
/// those of earlier launches, of the share sheet and of the process that shows notifications. Those two
/// leave the app's alone and only read which files they're for.
@MainActor
final class SystemUploads: NSObject {
    static let shared = SystemUploads()

    /// A part is done. Without a status there was no answer. The last number is how many parts of the
    /// same file are left. Each relay hears only of its own, by its `RelayCarrier.mark`, and says whether
    /// it's connected.
    var finished: [Data?: (_ transfer: Data, _ part: UInt64, _ status: UInt16?, _ body: Data, _ left: Int) -> Bool] = [:]
    /// A file didn't get there, and nobody was connected to hear it.
    var failedWhileClosed: () -> Void = {}
    /// The same for a download. If the status is 200, the part is in its place.
    var downloaded: (_ transfer: Data, _ part: UInt64, _ status: UInt16?, _ left: Int) -> Void = { _, _, _, _ in }
    /// How many bytes of a file still have to go or come.
    var moved: (_ transfer: Data, _ isSending: Bool, _ left: UInt64) -> Void = { _, _, _ in }
    /// iOS woke Bound to hear what happened. Whatever is new then starts later, so that a file which
    /// keeps failing can't use up the battery.
    var isWoken = false

    /// A file that iOS is busy with. Another device could have given its own file the same name.
    private struct File: Hashable {
        let transfer: Data
        let isSending: Bool
        /// Which other person's relay it goes to. The owner's has none.
        let place: Data?
    }
    /// An upload that iOS is busy with.
    struct Upload: Hashable {
        let transfer: Data
        let place: Data?
    }
    private struct Part {
        let task: URLSessionTask
        var left: UInt64
    }

    private var sessions: [String: URLSession] = [:]
    /// The names of this process's own sessions: one for uploads, so that they don't hold up downloads.
    private var own: [Bool: String] = [:]
    private var busy: [File: [UInt64: Part]] = [:] {
        didSet { if Set(busy.keys) != Set(oldValue.keys) { note() } }
    }
    /// What an earlier share sheet handed over, if the app hasn't run since.
    private lazy var earlier = Self.noted(true)
    private var bodies: [String: Data] = [:]
    private var waiting: [String: () -> Void] = [:]
    /// Files of which the last part came, failed or was taken back during this launch.
    private var ended: Set<Data> = []
    /// The sessions among those that have told everything.
    private var heard: Set<String> = []

    /// Random names, which have to last for as long as iOS knows them.
    nonisolated static let namesKey = "uploads" + (profile.map { "-\($0)" } ?? "")
    private static let downloads = "us.hauken.bound.downloads."
    private static let settings = UserDefaults(suiteName: appGroup)
    private let isInNotice: Bool = {
        #if DEBUG
        if ProcessInfo.processInfo.environment["BOUND_TEST_NOTICE"] != nil { return true }
        #endif
        return Bundle.main.bundleIdentifier?.hasSuffix(".notice") == true
    }()
    private let isInShareSheet = Bundle.main.bundleIdentifier?.hasSuffix(".share") == true
    private static func busyKey(_ inShareSheet: Bool) -> String { namesKey + (inShareSheet ? "-share" : "-app") }
    private static let appDownloadsKey = namesKey + "-app-downloads"
    private static let noticeDownloadsKey = namesKey + "-notice"
    private static func noted(_ inShareSheet: Bool) -> [Upload] {
        (settings?.stringArray(forKey: busyKey(inShareSheet)) ?? []).compactMap { noted in
            let words = noted.split(separator: " ").map { Data(base64Encoded: String($0)) }
            return words.first?.map { Upload(transfer: $0, place: words.count > 1 ? words[1] : nil) }
        }
    }
    private static var names: [String] {
        get { settings?.stringArray(forKey: namesKey) ?? [] }
        set { settings?.set(newValue, forKey: namesKey) }
    }

    private var uploading: Set<Upload> { Set(busy.keys.filter(\.isSending).map { Upload(transfer: $0.transfer, place: $0.place) }) }
    private var downloading: Set<Data> { Set(busy.keys.filter { !$0.isSending }.map(\.transfer)) }

    func isUploading(_ transfer: Data) -> Bool { busy.keys.contains { $0.isSending && $0.transfer == transfer } }

    private func note() {
        if isInNotice {
            // When each began.
            let begun = downloading.map { ($0.base64EncodedString(), Date.now.timeIntervalSince1970) }
            return Self.settings?.set(Self.begunByNotice.merging(begun) { old, _ in old }, forKey: Self.noticeDownloadsKey) ?? ()
        }
        let all = isInShareSheet ? uploading.union(earlier) : uploading
        Self.settings?.set(all.map { [$0.transfer, $0.place].compactMap { $0?.base64EncodedString() }.joined(separator: " ") }, forKey: Self.busyKey(isInShareSheet))
        if !isInShareSheet { Self.settings?.set(downloading.map { $0.base64EncodedString() }, forKey: Self.appDownloadsKey) }
    }

    /// What notifications began to download in the last minute. The app can't see it for as long as that
    /// process holds on to its session.
    private static var begunByNotice: [String: Double] {
        let all = settings?.dictionary(forKey: noticeDownloadsKey) as? [String: Double] ?? [:]
        return all.filter { abs(Date.now.timeIntervalSince1970 - $0.value) < 60 }
    }
    /// Whether some of it can't be seen yet, so that it's worth another look in a minute.
    private(set) var isLeftToNotice = false

    /// The files that iOS is still busy with, from this launch or an earlier one.
    func transfers() async -> (uploads: [Upload], downloads: [Data]) {
        if isInShareSheet { return (Array(uploading.union(earlier).union(Self.noted(false))), []) }
        if isInNotice {
            let others = (Self.settings?.stringArray(forKey: Self.appDownloadsKey) ?? []) + Self.begunByNotice.keys
            return ([], Array(downloading.union(others.compactMap { Data(base64Encoded: $0) })))
        }
        for name in Self.names where !own.values.contains(name) {
            let session = session(name)
            let tasks = await session.allTasks.filter { $0.state != .completed }
            for task in tasks {
                guard let (file, part) = Self.read(task) else { continue }
                busy[file, default: [:]][part] = Part(task: task, left: Self.left(of: task))
            }
            // Nothing is left in it, so it needn't be looked at again.
            if tasks.isEmpty, waiting[name] == nil, Self.begunByNotice.isEmpty { forget(name) }
        }
        // The owner is here now, so the relay is asked again, and they start at once.
        if !isWoken { for file in delayed { takeBack(file.transfer) } }
        let hidden = Set(Self.begunByNotice.keys.compactMap { Data(base64Encoded: $0) }).subtracting(downloading).subtracting(ended)
        isLeftToNotice = !hidden.isEmpty
        for (file, parts) in busy { moved(file.transfer, file.isSending, parts.values.map(\.left).reduce(0, +)) }
        // From here on, the app keeps track of what the share sheet handed over.
        Self.settings?.removeObject(forKey: Self.busyKey(true))
        return (Array(uploading), Array(downloading.union(hidden)))
    }

    /// Downloads from when iOS woke Bound that have yet to start.
    private var delayed: [File] {
        busy.filter { file, parts in !file.isSending && parts.values.contains { ($0.task.earliestBeginDate ?? .distantPast) > .now } }.map(\.key)
    }

    /// The same for uploads. Those that only give somebody nearby a head start don't count.
    private var delayedUploads: [File] {
        busy.filter { file, parts in
            file.isSending && parts.values.contains { Self.words(of: $0.task).last == Self.late[...] && ($0.task.earliestBeginDate ?? .distantPast) > .now }
        }.map(\.key)
    }
    private nonisolated static let late = "late"

    /// Takes back what waits only because iOS had woken Bound, once this relay can be reached. Until then iOS
    /// keeps it, as it may get there without Bound. Says whether there was any, so that it's handed over again.
    func takeBackDelayed(from place: Data?) -> Bool {
        let delayed = isWoken ? [] : delayedUploads.filter { $0.place == place }
        for file in delayed { takeBack(file.transfer, from: place) }
        return !delayed.isEmpty
    }

    /// The owner opened Bound. Says whether something of the owner's relay was waiting for that.
    func opened() -> Bool {
        isWoken = false
        return !delayed.isEmpty || delayedUploads.contains { $0.place == nil }
    }

    func handOver(_ uploads: [RelayUpload], of transfer: Data, to place: Data?, notBefore: Date, allowsCellular: Bool) {
        let session = ownSession(isSending: true)
        for upload in uploads {
            guard let request = request("PUT", upload.url, upload.proof, as: "Bound-Part", allowsCellular) else { continue }
            let task = session.uploadTask(with: request, fromFile: URL(filePath: upload.path))
            task.countOfBytesClientExpectsToSend = Int64(clamping: upload.bytes)
            start(task, File(transfer: transfer, isSending: true, place: place), upload.part, upload.bytes, place: place?.base64EncodedString(), notBefore: notBefore)
        }
        log.debug("Handed over", .file(transfer), .number(uploads.count))
    }

    func handOver(_ downloads: [RelayDownload], of transfer: Data, allowsCellular: Bool) {
        let session = ownSession(isSending: false)
        let file = File(transfer: transfer, isSending: false, place: nil)
        var last: UInt64?
        for download in downloads {
            // It came while the relay was asked.
            let there = try? FileManager.default.attributesOfItem(atPath: download.path)[.size] as? UInt64
            guard there != download.bytes else {
                last = download.part
                continue
            }
            guard var request = request("GET", download.url, download.proof, as: "Bound-Fetch", allowsCellular) else { continue }
            // Otherwise it could come compressed, and be of another length.
            request.setValue("identity", forHTTPHeaderField: "Accept-Encoding")
            let task = session.downloadTask(with: request)
            task.countOfBytesClientExpectsToReceive = Int64(clamping: download.bytes)
            start(task, file, download.part, download.bytes, place: Self.short(download.path))
        }
        log.debug("Handed over", .file(transfer), .number(downloads.count))
        if let last { downloaded(transfer, last, 200, busy[file]?.count ?? 0) }
    }

    private func request(_ method: String, _ url: String, _ proof: String, as header: String, _ allowsCellular: Bool) -> URLRequest? {
        guard var request = try? RelayWeb.request(method, url, timeout: 60) else { return nil }
        request.setValue(proof, forHTTPHeaderField: header)
        request.allowsCellularAccess = allowsCellular
        return request
    }

    private func start(_ task: URLSessionTask, _ file: File, _ part: UInt64, _ bytes: UInt64, place: String? = nil, notBefore: Date = .distantPast) {
        // Base64 has no "-".
        let isLate = isWoken && file.isSending
        let words = [file.transfer.base64EncodedString(), "\(part)"] + (place.map { [$0] } ?? (isLate ? ["-"] : [])) + (isLate ? [Self.late] : [])
        task.taskDescription = words.joined(separator: " ")
        // iOS wakes Bound only for what ends once the process that began it is gone. The one that shows a
        // notification is done by then.
        let start = isWoken ? max(notBefore, .now + 600) : isInNotice ? .now + 10 : notBefore
        if start > .now { task.earliestBeginDate = start }
        busy[file, default: [:]][part] = Part(task: task, left: bytes)
        #if DEBUG
        // A simulator would use the Mac's network.
        if RelayLink.pretendsCellular, task.originalRequest?.allowsCellularAccess == false { return }
        #endif
        task.resume()
    }

    /// What goes to one relay, and what comes from it.
    func takeBack(_ transfer: Data, from place: Data?) { takeBack { $0.transfer == transfer && $0.place == place } }

    func takeBack(_ transfer: Data) { takeBack { $0.transfer == transfer } }

    func takeBackAll() { takeBack { _ in true } }

    private func takeBack(_ isMeant: (File) -> Bool) {
        for (file, parts) in busy.filter({ isMeant($0.key) }) {
            // What's cancelled isn't in the list any more, so nobody hears of it.
            busy[file] = nil
            if !file.isSending { ended.insert(file.transfer) }
            let transfer = file.transfer
            log.debug("Taken back", .file(transfer))
            for part in parts.values { part.task.cancel() }
        }
    }

    /// iOS launched Bound because a session has news. Call `done` once that's dealt with.
    func woken(for name: String, done: @escaping () -> Void) {
        waiting[name] = done
        heard.remove(name)
        _ = session(name)
    }

    /// Waits until iOS has told everything it woke Bound for. That takes a moment.
    func hearAll() async {
        for _ in 0..<30 where !heard.isSuperset(of: waiting.keys) { try? await Task.sleep(for: .milliseconds(100)) }
    }

    /// Everything was dealt with, so iOS may let Bound sleep again.
    func sleep() {
        let done = waiting.values
        waiting = [:]
        for done in done { done() }
    }

    private func ownSession(isSending: Bool) -> URLSession {
        if let name = own[isSending] { return session(name) }
        let name = (isSending ? "us.hauken.bound.uploads." : Self.downloads) + UUID().uuidString
        own[isSending] = name
        Self.names.append(name)
        return session(name)
    }

    private func session(_ name: String) -> URLSession {
        if let session = sessions[name] { return session }
        let settings = URLSessionConfiguration.background(withIdentifier: name)
        settings.sharedContainerIdentifier = appGroup
        settings.sessionSendsLaunchEvents = true
        settings.isDiscretionary = false
        // A file can wait this long for its device. The relay lets a phone download for a day.
        settings.timeoutIntervalForResource = name.hasPrefix(Self.downloads) ? 86400 : 30 * 86400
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

    /// An upload can name a person's relay in the third place, and a download has its file there.
    private nonisolated static func words(of task: URLSessionTask) -> [Substring] {
        task.taskDescription?.split(separator: " ", maxSplits: task is URLSessionDownloadTask ? 2 : 3) ?? []
    }

    private nonisolated static func read(_ task: URLSessionTask) -> (file: File, part: UInt64)? {
        let words = words(of: task)
        guard words.count >= 2, let transfer = Data(base64Encoded: String(words[0])), let part = UInt64(words[1]) else { return nil }
        let isSending = !(task is URLSessionDownloadTask)
        return (File(transfer: transfer, isSending: isSending, place: isSending && words.count > 2 ? Data(base64Encoded: String(words[2])) : nil), part)
    }

    private nonisolated static func left(of task: URLSessionTask) -> UInt64 {
        let (all, done) = task is URLSessionDownloadTask
            ? (task.countOfBytesClientExpectsToReceive, task.countOfBytesReceived) : (task.countOfBytesClientExpectsToSend, task.countOfBytesSent)
        return UInt64(clamping: max(all, 0) - done)
    }

    private func note(_ left: UInt64, of task: URLSessionTask) {
        guard let (file, part) = Self.read(task), busy[file]?[part]?.task === task else { return }
        busy[file]?[part]?.left = left
        moved(file.transfer, file.isSending, busy[file]?.values.map(\.left).reduce(0, +) ?? 0)
    }

    private func isOver(_ task: URLSessionTask, status: UInt16?) {
        let body = task.taskDescription.flatMap { bodies.removeValue(forKey: $0) } ?? Data()
        guard let (file, part) = Self.read(task) else { return }
        let isKnown = busy[file]?[part]?.task === task
        if isKnown { busy[file]?[part] = nil }
        let left = busy[file]?.count ?? 0
        if left == 0 {
            busy[file] = nil
            if !file.isSending { ended.insert(file.transfer) }
        }
        if file.isSending {
            // One that was taken back, or that ended before this launch. The relay is asked about those.
            guard isKnown else { return }
            let isHeard = finished[file.place]?(file.transfer, part, status, body, left) ?? false
            if !isHeard, left == 0, !(200..<300).contains(status ?? 0) { failedWhileClosed() }
        } else if isKnown || status == 200 {
            downloaded(file.transfer, part, status, left)
        }
    }

    /// iOS follows redirects by itself while Bound is closed, but the relay the owner chose never sends any. An
    /// answer from elsewhere counts as none, so the relay is asked again.
    private nonisolated static func answer(to task: URLSessionTask) -> HTTPURLResponse? {
        guard let answer = task.response as? HTTPURLResponse, answer.url == task.originalRequest?.url else { return nil }
        return answer
    }

    // MARK: Where parts go

    /// iOS can move the app's folders when it updates the app, so only the rest of a path is kept.
    private nonisolated static let root = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: appGroup)?.path ?? NSHomeDirectory()
    private nonisolated static func short(_ path: String) -> String { path.hasPrefix(root) ? String(path.dropFirst(root.count)) : path }

    /// Puts a part in its place, in one go. If its folder is gone, nobody wants it any more.
    private nonisolated static func keep(_ arrived: URL, from task: URLSessionTask) {
        guard answer(to: task)?.statusCode == 200,
              let place = task.taskDescription?.split(separator: " ", maxSplits: 2).last, place.hasPrefix("/") else { return }
        // Bound reads it while the iPhone is locked too, as long as it was unlocked once.
        try? FileManager.default.setAttributes([.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication], ofItemAtPath: arrived.path)
        if rename(arrived.path, root + place) != 0 { log.notice("Part not kept", .number(Int(errno))) }
    }
}

// The sessions call these on the main queue.
extension SystemUploads: URLSessionDataDelegate, URLSessionDownloadDelegate {
    nonisolated func urlSession(
        _ session: URLSession, task: URLSessionTask, didSendBodyData bytesSent: Int64, totalBytesSent: Int64, totalBytesExpectedToSend: Int64
    ) {
        let left = Self.left(of: task)
        MainActor.assumeIsolated { note(left, of: task) }
    }

    nonisolated func urlSession(
        _ session: URLSession, downloadTask: URLSessionDownloadTask, didWriteData bytesWritten: Int64, totalBytesWritten: Int64,
        totalBytesExpectedToWrite: Int64
    ) {
        let left = Self.left(of: downloadTask)
        MainActor.assumeIsolated { note(left, of: downloadTask) }
    }

    /// iOS deletes the file once this returns.
    nonisolated func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask, didFinishDownloadingTo location: URL) {
        Self.keep(location, from: downloadTask)
    }

    nonisolated func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        guard let name = dataTask.taskDescription else { return }
        MainActor.assumeIsolated {
            // Its answers are a word or two.
            if bodies[name, default: Data()].count + data.count <= 1024 { bodies[name, default: Data()].append(data) }
        }
    }

    nonisolated func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) {
        let status = error == nil ? Self.answer(to: task).flatMap { UInt16(exactly: $0.statusCode) } : nil
        if let error, let (file, _) = Self.read(task) { log.debug("Part broke off", .file(file.transfer), .error(error)) }
        MainActor.assumeIsolated { isOver(task, status: status) }
    }

    nonisolated func urlSessionDidFinishEvents(forBackgroundURLSession session: URLSession) {
        guard let name = session.configuration.identifier else { return }
        MainActor.assumeIsolated { _ = heard.insert(name) }
    }

    /// The share sheet or a notification still has it. It's looked at again later.
    nonisolated func urlSession(_ session: URLSession, didBecomeInvalidWithError error: (any Error)?) {
        guard let name = session.configuration.identifier else { return }
        MainActor.assumeIsolated { if sessions[name] === session { sessions[name] = nil } }
    }
}
#endif
