import ImageIO
import Photos
import Synchronization
import UIKit
import UniformTypeIdentifiers

private let log = Log("inbox")

/// Saves photos and videos in Photos, and everything else in the Files app, also a folder full of photos.
struct PhoneInbox: Inbox {
    nonisolated(unsafe) static let settings = UserDefaults(suiteName: appGroup)

    enum Setting {
        static let suffix = profile.map { "-\($0)" } ?? ""
        static let saved = "savedFiles" + suffix
    }

    private enum Way: String, CaseIterable { case photos, files }

    /// The Files app shows this as the Bound folder. Never put anything else in it.
    static let folder = URL.documentsDirectory

    var canReceive: Bool { true }
    var savesAutomatically: Bool { SavesAutomatically.isOn }

    func prepare(for file: TransferInfo) async {
        // Nobody would see the question, such as after Save in a notification.
        guard await UIApplication.shared.applicationState != .background else { return }
        if Self.libraryType(name: file.name, mediaType: file.mediaType) != nil { _ = await PHPhotoLibrary.requestAuthorization(for: .addOnly) }
    }

    func place(_ file: ArrivedFile) async throws {
        guard Self.entry(of: file.transfer) == nil else { return }
        if file.isFolder { return try saveUnpacked(file) }
        for way in Way.allCases where Self.hasLeft(file, by: way) { return Self.remember(file, way) }
        if let type = Self.libraryType(name: file.name, mediaType: file.mediaType), try await saveInPhotos(file, as: type) { return }
        try saveInFiles(file)
    }

    /// Returns `false` if Photos may not or won't take it.
    private func saveInPhotos(_ file: ArrivedFile, as type: UTType) async throws -> Bool {
        // Nobody would see the question now, so the file waits until Bound is opened.
        if PHPhotoLibrary.authorizationStatus(for: .addOnly) == .notDetermined, await UIApplication.shared.applicationState == .background {
            throw CocoaError(.userCancelled)
        }
        guard await PHPhotoLibrary.requestAuthorization(for: .addOnly) == .authorized else { return false }
        let copy = try Self.copy(file, for: .photos)
        guard Self.canBeShown(copy, as: type) else {
            Self.discardCopy(of: file, for: .photos)
            return false
        }
        do {
            try await PHPhotoLibrary.shared().performChanges {
                let options = PHAssetResourceCreationOptions()
                (options.originalFilename, options.contentType, options.shouldMoveFile) = (file.name, type, true)
                PHAssetCreationRequest.forAsset().addResource(with: type.conforms(to: .movie) ? .video : .photo, fileURL: copy, options: options)
            }
        } catch where !Self.hasLeft(file, by: .photos) {
            Self.discardCopy(of: file, for: .photos)
            // Photos can be out of reach until the iPhone is unlocked, and takes the file then.
            guard await UIApplication.shared.isProtectedDataAvailable else { throw error }
            log.notice("Not taken by Photos", .file(file.transfer), .error(error))
            return false
        } catch {}
        Self.remember(file, .photos)
        return true
    }

    private func saveInFiles(_ file: ArrivedFile) throws {
        let copy = try Self.copy(file, for: .files)
        do {
            try FileManager.default.createDirectory(at: Self.folder, withIntermediateDirectories: true)
            let place = try placeFile(path: copy.path, folder: Self.folder.path, name: file.name)
            Self.remember(file, .files, as: URL(filePath: place).lastPathComponent)
        } catch {
            Self.discardCopy(of: file, for: .files)
            throw error
        }
    }

    private func saveUnpacked(_ file: ArrivedFile) throws {
        try Self.makeCopies()
        try FileManager.default.createDirectory(at: Self.folder, withIntermediateDirectories: true)
        let place = unpackingPlace(of: file.transfer, in: Self.copies)
        Self.remember(try saveFolder(file, by: place, in: Self.folder), for: file.transfer)
        try? FileManager.default.removeItem(at: place)
    }

    /// What Photos should take it as, or `nil` if it isn't a photo or video.
    private static func libraryType(name: String, mediaType: String?) -> UTType? {
        guard let said = mediaType.flatMap({ UTType(mimeType: $0) }), said.isForPhotos else { return nil }
        let named = UTType(filenameExtension: URL(filePath: name).pathExtension)
        return named?.isForPhotos == true ? named : said
    }

    /// Photos takes anything with the right name, even what nobody could ever see there.
    private static func canBeShown(_ file: URL, as type: UTType) -> Bool {
        if type.conforms(to: .movie) { return UIVideoAtPathIsCompatibleWithSavedPhotosAlbum(file.path) }
        guard let source = CGImageSourceCreateWithURL(file as CFURL, nil) else { return false }
        return CGImageSourceGetType(source) != nil && CGImageSourceGetCount(source) > 0
    }

    // MARK: Saving only once

    // Bound can be stopped after a file was saved and before anyone knows. So it isn't the file that
    // goes, but a copy in a folder of its own. If the folder is there without the copy, the file was
    // saved. A copy takes no space, since the file system keeps what's the same only once.

    private static let copies = URL.applicationSupportDirectory.appending(path: "Leaving" + Setting.suffix)

    private static func place(of file: ArrivedFile, for way: Way) -> URL {
        copies.appending(path: file.transfer.map { String(format: "%02x", $0) }.joined() + "-\(way)")
    }

    private static func makeCopies() throws {
        try FileManager.default.createDirectory(at: copies, withIntermediateDirectories: true)
        var folder = copies, values = URLResourceValues()
        values.isExcludedFromBackup = true
        try folder.setResourceValues(values)
    }

    private static func copy(_ file: ArrivedFile, for way: Way) throws -> URL {
        let (files, place) = (FileManager.default, place(of: file, for: way))
        let new = place.appendingPathExtension("new")
        for old in [place, new] where files.fileExists(atPath: old.path) { try files.removeItem(at: old) }
        try makeCopies()
        try files.createDirectory(at: new, withIntermediateDirectories: true)
        let copy = new.appending(path: file.name)
        try files.copyItem(at: URL(filePath: file.path), to: copy)
        // Files arrive while the iPhone is locked too, as long as it was unlocked once.
        try files.setAttributes([.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication], ofItemAtPath: copy.path)
        try files.moveItem(at: new, to: place)
        return place.appending(path: file.name)
    }

    private static func hasLeft(_ file: ArrivedFile, by way: Way) -> Bool {
        (try? FileManager.default.contentsOfDirectory(atPath: place(of: file, for: way).path))?.isEmpty == true
    }

    private static func discardCopy(of file: ArrivedFile, for way: Way) {
        try? FileManager.default.removeItem(at: place(of: file, for: way))
    }

    /// Deletes what a crash left behind, once no sender can still ask about it.
    static func discardLeftovers() {
        settleUnpacking(in: copies, for: folder) { remember($0, for: $1) }
        let old = (try? FileManager.default.contentsOfDirectory(at: copies, includingPropertiesForKeys: [.creationDateKey])) ?? []
        for copy in old {
            let made = try? copy.resourceValues(forKeys: [.creationDateKey]).creationDate
            if let made, made < .now - 60 * 24 * 60 * 60 { try? FileManager.default.removeItem(at: copy) }
        }
    }

    // MARK: Where files are

    /// Each entry has the transfer, the way it went, and its name in the Bound folder. "zip" comes after that
    /// if it's a folder that stayed packed.
    private static var entries: [[String]] { settings?.array(forKey: Setting.saved) as? [[String]] ?? [] }
    private static let writing = Mutex(())

    private static func entry(of transfer: Data) -> [String]? {
        let id = transfer.base64EncodedString()
        return entries.last { $0.first == id }
    }

    private static func remember(_ file: ArrivedFile, _ way: Way, as name: String = "") {
        #if DEBUG
        // A test stops Bound at the worst moment.
        if ProcessInfo.processInfo.environment["BOUND_TEST_STOP"] != nil { _exit(1) }
        #endif
        add([file.transfer.base64EncodedString(), way.rawValue, name])
        discardCopy(of: file, for: way)
    }

    private static func remember(_ saved: SavedFolder, for transfer: Data) {
        #if DEBUG
        if ProcessInfo.processInfo.environment["BOUND_TEST_STOP"] != nil { _exit(1) }
        #endif
        add([transfer.base64EncodedString(), Way.files.rawValue, saved.name] + (saved.isZip ? ["zip"] : []))
    }

    private static func add(_ entry: [String]) {
        // Two files can be saved at the same time.
        writing.withLock { _ in settings?.set(Array((entries + [entry]).suffix(2000)), forKey: Setting.saved) }
    }

    func isSavedAsZip(_ file: TransferInfo) -> Bool { file.isFolder && savedPlace(of: file) != nil && (Self.entry(of: file.id)?.count ?? 0) > 3 }

    func savedPlace(of file: TransferInfo) -> SavedPlace? {
        guard file.status == .delivered, !file.isSending, let entry = Self.entry(of: file.id), entry.count >= 3 else { return nil }
        guard entry[1] == Way.files.rawValue else { return .photos }
        let place = Self.folder.appending(path: entry[2])
        return .files(!entry[2].isEmpty && FileManager.default.fileExists(atPath: place.path) ? place : nil)
    }

    func forgetPlaces() {
        Self.settings?.removeObject(forKey: Setting.saved)
        try? FileManager.default.removeItem(at: Self.copies)
    }
}

private extension UTType {
    var isForPhotos: Bool { conforms(to: .image) || conforms(to: .movie) }
}

let deviceInbox = PhoneInbox()
