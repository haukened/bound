import CryptoKit
import Foundation
import OSLog
import Synchronization

/// Writes to the system's log, and to Bound's own while the owner has it on.
///
/// People attach the latter to public bug reports. So an entry is made of fixed text and details of a
/// few kinds, and there's no way to put in a name, an address or anything else that varies freely.
struct Log: Sendable {
    private let category: StaticString
    private let logger: Logger

    init(_ category: StaticString) {
        self.category = category
        logger = Logger(subsystem: "us.hauken.bound", category: "\(category)")
    }

    func error(_ what: StaticString, _ details: LogDetail...) { write(what, details, .error) }
    func notice(_ what: StaticString, _ details: LogDetail...) { write(what, details, .default) }
    /// Only of interest while looking for a problem.
    func debug(_ what: StaticString, _ details: LogDetail...) { write(what, details, .debug) }

    private func write(_ what: StaticString, _ details: [LogDetail], _ level: OSLogType) {
        let shown = details.map { $0.shown(nil) }.joined(separator: " ")
        logger.log(level: level, "\(what, privacy: .public) \(shown, privacy: .public)")
        DebugLog.add("\(category)", what, details)
    }
}

/// What an entry can say apart from its fixed text.
enum LogDetail: Sendable {
    case number(Int)
    case error(kind: String)
    case state(String)
    case labelled(StaticString, Data)

    static func error(_ error: any Error) -> Self { .error(kind: error.kind) }
    static func device(_ id: Data) -> Self { .labelled("device", id) }
    static func person(_ id: Data) -> Self { .labelled("person", id) }
    static func file(_ id: Data) -> Self { .labelled("file", id) }
    // Each of these is a fixed set of cases, without any text from elsewhere.
    static func state(_ problem: RelayProblem) -> Self { .state(String(describing: problem)) }
    static func state(_ refusal: RelayRefusal) -> Self { .state(String(describing: refusal)) }
    static func state(_ status: TransferStatus) -> Self { .state(String(describing: status)) }
    static func state(_ ending: PairingEnding) -> Self { .state(String(describing: ending)) }
    static func state(_ why: NotDeleted) -> Self { .state(String(describing: why)) }
    static func state(_ copy: RelayCopy) -> Self { .state("relay:\(copy)") }

    /// Without a salt, IDs are left out.
    fileprivate func shown(_ salt: Data?) -> String {
        switch self {
        case .number(let number): return "\(number)"
        case .error(let text), .state(let text): return text
        case .labelled(let what, let id):
            guard let salt else { return "\(what)" }
            // The same thing has another label in every log.
            let code = HMAC<SHA256>.authenticationCode(for: id, using: SymmetricKey(data: salt))
            return "\(what)-" + code.prefix(3).map { String(format: "%02x", $0) }.joined()
        }
    }
}

/// The log that the owner can turn on, read and share. It stays on this device unless they do.
enum DebugLog {
    private struct About: Codable {
        let salt: Data
        /// When it ends, or did.
        var end: Date
    }

    static let longest: TimeInterval = 24 * 3600
    private static let kept: TimeInterval = 7 * 24 * 3600
    private static let largest = 5_000_000
    private static let folder = Mutex<URL?>(nil)

    /// Uses this folder from now on. There's no log before that.
    static func keep(in new: URL) {
        folder.withLock { folder in
            folder = new
            if let about = about(in: new), about.end + kept < .now { try? FileManager.default.removeItem(at: new) }
        }
    }

    static var isOn: Bool { folder.withLock { $0.flatMap(about)?.end ?? .distantPast } > .now }

    /// The log's file, if there's one. It has everything that would be shared.
    static var file: URL? {
        folder.withLock { $0.map(file) }.flatMap { FileManager.default.fileExists(atPath: $0.path) ? $0 : nil }
    }

    /// Starts a new one, in place of any before.
    static func start() throws {
        try folder.withLock { folder in
            guard var folder else { return }
            try? FileManager.default.removeItem(at: folder)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try folder.setResourceValues(values)
            // Unlike the screen, with the system's own build.
            let system = ProcessInfo.processInfo.operatingSystemVersionString.replacing("Version ", with: "")
            let first = "Bound \(ThisBound.version), \(ThisBound.system) \(system)\n"
            try Data(first.utf8).write(to: file(in: folder))
            let salt = SymmetricKey(size: .bits256).withUnsafeBytes { Data($0) }
            try save(About(salt: salt, end: .now + longest), in: folder)
        }
    }

    static func stop() throws {
        try folder.withLock { folder in
            guard let folder, var about = about(in: folder), about.end > .now else { return }
            about.end = .now
            try save(about, in: folder)
        }
    }

    /// Deletes it, and turns it off.
    static func forget() { folder.withLock { folder in if let folder { try? FileManager.default.removeItem(at: folder) } } }

    fileprivate static func add(_ category: String, _ what: StaticString, _ details: [LogDetail]) {
        folder.withLock { folder in
            // Read each time, because the share sheet is a process of its own and writes here too.
            guard let folder, let about = about(in: folder), about.end > .now else { return }
            let entry = ([Date.now.formatted(.iso8601.time(includingFractionalSeconds: true)), category, "\(what)"] + details.map { $0.shown(about.salt) })
            let line = Data((entry.joined(separator: " ") + "\n").utf8)
            let descriptor = open(file(in: folder).path, O_WRONLY | O_APPEND)
            guard descriptor >= 0 else { return }
            let handle = FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
            // Once it's full, the beginning is worth more: it has what led to the problem.
            guard let size = try? handle.seekToEnd(), size + UInt64(line.count) <= largest else { return }
            try? handle.write(contentsOf: line)
        }
    }

    private static func file(in folder: URL) -> URL { folder.appending(path: "Bound log.txt") }

    private static func about(in folder: URL) -> About? {
        (try? Data(contentsOf: folder.appending(path: "about.plist"))).flatMap { try? PropertyListDecoder().decode(About.self, from: $0) }
    }

    private static func save(_ about: About, in folder: URL) throws {
        try PropertyListEncoder().encode(about).write(to: folder.appending(path: "about.plist"), options: .atomic)
    }
}

/// Which Bound this is, for the screen and for reports.
enum ThisBound {
    /// Such as "0.3.0 (75)". Test versions share the first number, so the second is always there.
    static var version: String {
        let info = Bundle.main.infoDictionary
        return "\(info?["CFBundleShortVersionString"] ?? "?") (\(info?["CFBundleVersion"] ?? "?"))"
    }

    #if os(iOS)
    static let system = "iOS"
    #else
    static let system = "macOS"
    #endif

    /// Such as "Bound 0.3.0 (75), macOS 26.2".
    static var description: String {
        let number = ProcessInfo.processInfo.operatingSystemVersion
        let patch = number.patchVersion == 0 ? "" : ".\(number.patchVersion)"
        return "Bound \(version), \(system) \(number.majorVersion).\(number.minorVersion)\(patch)"
    }
}
