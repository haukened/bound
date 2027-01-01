import AppKit
import Synchronization

/// Saves files in a folder of the owner's choice, at first Downloads.
struct FolderInbox: Inbox {
    enum Failure: Error { case missing }

    nonisolated(unsafe) static let settings = profile.map { UserDefaults(suiteName: "us.hauken.bound.\($0)")! } ?? .standard

    /// Where files go until the owner chooses. Tests stay out of Downloads.
    static let usual = profile.map { URL.temporaryDirectory.appending(path: "\($0)/Downloads") } ?? .downloadsDirectory

    enum Setting {
        static let folder = "inboxFolder"
        static let savesAutomatically = "savesAutomatically"
        static let isChosen = "inboxIsChosen"
        static let saved = "savedFiles"
        static let zips = "savedAsZip"
        /// Which folder each transfer is unpacked in now.
        static let unpacking = "unpacking"
    }

    var canReceive: Bool { true }
    var savesAutomatically: Bool { Self.settings.bool(forKey: Setting.savesAutomatically) }

    /// Where files go now, or `nil` if the folder is gone or can't be written to.
    var folder: URL? { try? withFolder { $0 } }

    func place(_ file: ArrivedFile) throws {
        // Bound may have stopped after saving it, but before the core knew.
        let saved = Self.settings.dictionary(forKey: Setting.saved)?[file.transfer.base64EncodedString()] as? String
        if let saved, FileManager.default.fileExists(atPath: saved) { return }
        if file.isFolder { return try withFolder { try saveUnpacked(file, in: $0) } }
        // macOS then warns before it opens the file. It's marked first, so that it's never there without.
        try Self.quarantine(URL(filePath: file.path))
        let place = try withFolder { try placeFile(path: file.path, folder: $0.path, name: file.name) }
        try? Self.quarantine(URL(filePath: place))
        remember(place, for: file.transfer)
    }

    /// Unpacks a folder under a hidden name in the inbox, which is on the same disk.
    private func saveUnpacked(_ file: ArrivedFile, in folder: URL) throws {
        let hidden = unpackingPlace(of: file.transfer, in: folder)
        Self.noteUnpacking(file.transfer, in: folder)
        remember(try saveFolder(file, by: hidden, in: folder, marking: Marking()), in: folder, for: file.transfer)
        try? FileManager.default.removeItem(at: hidden)
        Self.noteUnpacking(file.transfer, in: nil)
    }

    /// macOS marks what an app in the sandbox writes, but Bound doesn't rely on that.
    private final class Marking: UnpackingProgress {
        func made(path: String) -> Bool { (try? quarantine(URL(filePath: path))) != nil }
    }

    static func noteUnpacking(_ transfer: Data, in folder: URL?) {
        writing.withLock { _ in
            var all = settings.dictionary(forKey: Setting.unpacking) ?? [:]
            all[transfer.base64EncodedString()] = folder?.path
            settings.set(all, forKey: Setting.unpacking)
        }
    }

    /// Cleans up in the inbox after a Bound that was stopped while it unpacked a folder. It only looks where it noted
    /// that it did: the inbox has other files too, and what looks like Bound's there may be from anybody.
    static func settleLeftovers() {
        try? deviceInbox.withFolder { folder in
            for (name, place) in settings.dictionary(forKey: Setting.unpacking) ?? [:] {
                guard let transfer = Data(base64Encoded: name), place as? String == folder.path else { continue }
                settleUnpacking(of: transfer, in: folder, for: folder) { deviceInbox.remember($0, in: folder, for: $1) }
                noteUnpacking(transfer, in: nil)
            }
        }
    }

    func forgetPlaces() {
        Self.settleLeftovers()
        for key in [Setting.saved, Setting.zips, Setting.unpacking] { Self.settings.removeObject(forKey: key) }
    }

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

    private func remember(_ saved: SavedFolder, in folder: URL, for transfer: Data) {
        if saved.isZip {
            Self.writing.withLock { _ in
                let zips = Self.settings.stringArray(forKey: Setting.zips) ?? []
                Self.settings.set(Array((zips + [transfer.base64EncodedString()]).suffix(500)), forKey: Setting.zips)
            }
        }
        remember(folder.appending(path: saved.name).path, for: transfer)
    }

    func isSavedAsZip(_ file: TransferInfo) -> Bool {
        file.isFolder && Self.place(of: file) != nil && Self.settings.stringArray(forKey: Setting.zips)?.contains(file.id.base64EncodedString()) == true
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
