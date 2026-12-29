import CryptoKit
import Foundation

let appGroup = "group.us.hauken.boundproto"

enum PartChoice: String, CaseIterable, Identifiable {
    case mib32 = "32 MiB", mib64 = "64 MiB", single = "One request"
    var id: String { rawValue }
    func bytes(for size: Int64) -> Int64 {
        switch self {
        case .mib32: 32 << 20
        case .mib64: 64 << 20
        case .single: max(size, 1)
        }
    }
}

enum OrderChoice: String, CaseIterable, Identifiable {
    case allAtOnce = "All at once", oneByOne = "One after another"
    var id: String { rawValue }
}

/// Settings shared by the app and the extension. The token is in the shared keychain.
struct Settings {
    private static let defaults = UserDefaults(suiteName: appGroup)!

    static var server: URL? {
        get { defaults.url(forKey: "server") }
        set { defaults.set(newValue, forKey: "server") }
    }
    static var parts: PartChoice {
        get { defaults.string(forKey: "parts").flatMap(PartChoice.init) ?? .mib64 }
        set { defaults.set(newValue.rawValue, forKey: "parts") }
    }
    static var order: OrderChoice {
        get { defaults.string(forKey: "order").flatMap(OrderChoice.init) ?? .allAtOnce }
        set { defaults.set(newValue.rawValue, forKey: "order") }
    }
    static var delaySeconds: Int {
        get { defaults.integer(forKey: "delay") }
        set { defaults.set(newValue, forKey: "delay") }
    }

    private static var query: [CFString: Any] {
        [kSecClass: kSecClassGenericPassword, kSecAttrService: "upload-token", kSecAttrAccessGroup: appGroup]
    }
    static var token: String? {
        get {
            var q = query
            q[kSecReturnData] = true
            var out: CFTypeRef?
            guard SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess, let d = out as? Data else { return nil }
            return String(data: d, encoding: .utf8)
        }
        set {
            SecItemDelete(query as CFDictionary)
            guard let newValue, !newValue.isEmpty else { return }
            var q = query
            q[kSecValueData] = Data(newValue.utf8)
            // Background uploads need it while the phone is locked.
            q[kSecAttrAccessible] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            let status = SecItemAdd(q as CFDictionary, nil)
            if status != errSecSuccess { Log.add("token_not_saved", ["status": "\(status)"]) }
        }
    }
    static var ready: Bool { server != nil && token != nil }
}

enum Files {
    static let root: URL = {
        let base = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: appGroup)!
        var dir = base.appending(path: "prototype", directoryHint: .isDirectory)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? dir.setResourceValues(values)
        return dir
    }()
    static var transfers: URL { root.appending(path: "transfers", directoryHint: .isDirectory) }
    static var log: URL { root.appending(path: "events.jsonl") }
}

/// The experiment record: one JSON line per event, written by both processes.
enum Log {
    static let process = Bundle.main.bundlePath.hasSuffix(".appex") ? "extension" : "app"

    static func add(_ event: String, _ fields: [String: String] = [:]) {
        var line = fields
        line["event"] = event
        line["process"] = process
        line["time"] = Date.now.ISO8601Format(.iso8601(timeZone: .gmt, includingFractionalSeconds: true))
        guard var data = try? JSONSerialization.data(withJSONObject: line, options: .sortedKeys) else { return }
        data.append(0x0A)
        // O_APPEND keeps lines from the two processes whole.
        let fd = open(Files.log.path, O_WRONLY | O_APPEND | O_CREAT, 0o600)
        guard fd >= 0 else { return }
        defer { close(fd) }
        _ = data.withUnsafeBytes { write(fd, $0.baseAddress, $0.count) }
    }
}

struct Transfer: Codable, Identifiable, Hashable {
    var id: String
    var name: String
    var type: String
    var size: Int64
    var sha256: String
    var partHashes: [String]
    var order: String
    var partChoice: String
    /// When a scheduled upload may start.
    var notBefore: Date?
    var created: Date
    var sessions: [String]

    var directory: URL { Files.transfers.appending(path: id, directoryHint: .isDirectory) }
    func partFile(_ n: Int) -> URL { directory.appending(path: "\(n).part") }
    private func resultFile(_ n: Int) -> URL { directory.appending(path: "\(n).result") }

    func save() throws {
        try JSONEncoder().encode(self).write(to: directory.appending(path: "record.json"), options: .atomic)
    }

    static func load(_ id: String) -> Transfer? {
        let url = Files.transfers.appending(path: "\(id)/record.json")
        return (try? Data(contentsOf: url)).flatMap { try? JSONDecoder().decode(Transfer.self, from: $0) }
    }
    static func all() -> [Transfer] {
        let ids = (try? FileManager.default.contentsOfDirectory(atPath: Files.transfers.path)) ?? []
        return ids.compactMap(load).sorted { $0.created > $1.created }
    }

    /// What this phone knows about a part: an HTTP status or an error, or nil while pending.
    func result(_ n: Int) -> String? { try? String(contentsOf: resultFile(n), encoding: .utf8) }
    func setResult(_ n: Int, _ value: String?) {
        if let value {
            try? value.write(to: resultFile(n), atomically: true, encoding: .utf8)
        } else {
            try? FileManager.default.removeItem(at: resultFile(n))
        }
    }

    static func accepted(_ result: String?) -> Bool { ["200", "201", "202"].contains(result) }
    var missing: [Int] { (1...partHashes.count).filter { !Self.accepted(result($0)) } }
    /// Every part was accepted, so the server has the whole file.
    var stored: Bool { missing.isEmpty }
    var problem: String? {
        (1...partHashes.count).compactMap(result).first { !Self.accepted($0) }
    }
}

enum PrepareError: LocalizedError {
    case empty, notEnoughSpace(Int64)
    var errorDescription: String? {
        switch self {
        case .empty: "The file is empty."
        case .notEnoughSpace(let n): "Needs \(n.formatted(.byteCount(style: .file))) of free space."
        }
    }
}

/// Splits a file into parts on disk and hashes them, one small chunk at a time.
func prepare(file: URL, name: String, type: String, progress: (Double) -> Void) throws -> Transfer {
    let size = Int64(try file.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0)
    guard size > 0 else { throw PrepareError.empty }
    let free = try Files.root.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey])
        .volumeAvailableCapacityForImportantUsage ?? .max
    guard free > size + (200 << 20) else { throw PrepareError.notEnoughSpace(size + (200 << 20)) }

    let id = (0..<16).map { _ in String(format: "%02x", UInt8.random(in: 0...255)) }.joined()
    let partSize = Settings.parts.bytes(for: size)
    var t = Transfer(id: id, name: name, type: type, size: size, sha256: "", partHashes: [],
                     order: Settings.order.rawValue, partChoice: Settings.parts.rawValue, created: .now, sessions: [])
    try FileManager.default.createDirectory(at: t.directory, withIntermediateDirectories: true)
    do {
        let input = try FileHandle(forReadingFrom: file)
        defer { try? input.close() }
        var whole = SHA256(), done: Int64 = 0
        let started = Date.now
        var lowestMemory = Int.max
        while done < size {
            let n = t.partHashes.count + 1
            FileManager.default.createFile(atPath: t.partFile(n).path, contents: nil)
            let output = try FileHandle(forWritingTo: t.partFile(n))
            defer { try? output.close() }
            var hash = SHA256(), inPart: Int64 = 0
            while inPart < partSize {
                let count = try autoreleasepool { () -> Int in
                    guard let chunk = try input.read(upToCount: Int(min(1 << 20, partSize - inPart))) else { return 0 }
                    try output.write(contentsOf: chunk)
                    hash.update(data: chunk)
                    whole.update(data: chunk)
                    return chunk.count
                }
                if count == 0 { break }
                inPart += Int64(count)
                done += Int64(count)
                #if os(iOS)
                lowestMemory = min(lowestMemory, os_proc_available_memory())
                #endif
                progress(Double(done) / Double(size))
            }
            if inPart == 0 { throw CocoaError(.fileReadCorruptFile) }
            t.partHashes.append(hash.finalize().hex)
        }
        t.sha256 = whole.finalize().hex
        try t.save()
        Log.add("prepared", ["id": id, "size": "\(size)", "parts": "\(t.partHashes.count)", "sha256": t.sha256,
                             "type": type, "part_size": t.partChoice, "seconds": String(format: "%.2f", -started.timeIntervalSinceNow),
                             "lowest_free_memory": "\(lowestMemory)"])
        return t
    } catch {
        try? FileManager.default.removeItem(at: t.directory)
        throw error
    }
}

extension Sequence where Element == UInt8 {
    var hex: String { map { String(format: "%02x", $0) }.joined() }
}
