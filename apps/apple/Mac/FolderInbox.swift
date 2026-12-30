import AppKit
import Synchronization

/// Saves files in a folder of the owner's choice, at first `Bound` in Downloads.
struct FolderInbox: Inbox {
    enum Failure: Error { case missing }

    nonisolated(unsafe) static let settings = profile.map { UserDefaults(suiteName: "us.hauken.bound.\($0)")! } ?? .standard

    /// Where files go until the owner chooses. Tests stay out of Downloads.
    static let usual = profile.map { URL.temporaryDirectory.appending(path: "\($0)/Downloads/Bound") } ?? .downloadsDirectory.appending(path: "Bound")

    enum Setting {
        static let folder = "inboxFolder"
        static let savesAutomatically = "savesAutomatically"
        static let isChosen = "inboxIsChosen"
        static let saved = "savedFiles"
    }

    var canReceive: Bool { true }
    var savesAutomatically: Bool { Self.settings.bool(forKey: Setting.savesAutomatically) }

    /// Where files go now, or `nil` if the folder is gone or can't be written to.
    var folder: URL? { try? withFolder { $0 } }

    func place(_ file: ArrivedFile) throws {
        // Bound may have stopped after saving it, but before the core knew.
        let saved = Self.settings.dictionary(forKey: Setting.saved)?[file.transfer.base64EncodedString()] as? String
        if let saved, FileManager.default.fileExists(atPath: saved) { return }
        // macOS then warns before it opens the file. It's marked first, so that it's never there without.
        try Self.quarantine(URL(filePath: file.path))
        let place = try withFolder { try placeFile(path: file.path, folder: $0.path, name: file.name) }
        try? Self.quarantine(URL(filePath: place))
        remember(place, for: file.transfer)
    }

    func forgetPlaces() { Self.settings.removeObject(forKey: Setting.saved) }

    /// Changes the folder to one that the owner picked.
    static func use(_ folder: URL) throws {
        let isScoped = folder.startAccessingSecurityScopedResource()
        defer { if isScoped { folder.stopAccessingSecurityScopedResource() } }
        settings.set(try folder.bookmarkData(options: .withSecurityScope), forKey: Setting.folder)
    }

    private func withFolder<T>(_ work: (URL) throws -> T) throws -> T {
        guard let bookmark = Self.settings.data(forKey: Setting.folder) else {
            let folder = Self.usual
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            return try work(folder)
        }
        var isStale = false
        let folder = try URL(resolvingBookmarkData: bookmark, options: .withSecurityScope, bookmarkDataIsStale: &isStale)
        let isScoped = folder.startAccessingSecurityScopedResource()
        defer { if isScoped { folder.stopAccessingSecurityScopedResource() } }
        guard FileManager.default.isWritableFile(atPath: folder.path) else { throw Failure.missing }
        if isStale { try? Self.use(folder) }
        return try work(folder)
    }

    private static func quarantine(_ file: URL) throws {
        var file = file
        var values = URLResourceValues()
        values.quarantineProperties = [
            kLSQuarantineTypeKey as String: kLSQuarantineTypeOtherAttachment as String,
            kLSQuarantineAgentNameKey as String: "Bound",
        ]
        try file.setResourceValues(values)
    }

    // MARK: Show in Finder

    private static let writing = Mutex(())

    private func remember(_ place: String, for transfer: Data) {
        // Two files can be saved at the same time.
        Self.writing.withLock { _ in Self.write(place, for: transfer) }
    }

    private static func write(_ place: String, for transfer: Data) {
        var saved = settings.dictionary(forKey: Setting.saved) ?? [:]
        // Only a convenience, so old ones needn't be exact.
        if saved.count >= 500 { saved = saved.filter { FileManager.default.fileExists(atPath: $0.value as? String ?? "") } }
        saved[transfer.base64EncodedString()] = place
        settings.set(saved, forKey: Setting.saved)
    }

    /// Where a file was saved, if it's known.
    static func place(of file: TransferInfo) -> URL? {
        guard file.status == .delivered, !file.isSending else { return nil }
        return (settings.dictionary(forKey: Setting.saved)?[file.id.base64EncodedString()] as? String).map { URL(filePath: $0) }
    }

    /// Never opens the file itself.
    static func showInFinder(_ file: TransferInfo) {
        guard let place = place(of: file) else { return }
        if FileManager.default.fileExists(atPath: place.path) {
            NSWorkspace.shared.activateFileViewerSelecting([place])
        } else {
            // It was moved. Its folder is the next best thing.
            NSWorkspace.shared.open(place.deletingLastPathComponent())
        }
    }
}

let deviceInbox = FolderInbox()
