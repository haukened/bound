import QuickLookThumbnailing
import SwiftUI
import UniformTypeIdentifiers

/// Why a file that was picked can't be sent.
enum PickFailure: Error {
    case unreadable, tooManyFiles, namesTooLong

    var problem: AppModel.Problem {
        switch self {
        case .unreadable: .init(title: "Not sent, file can't be read", detail: nil)
        case .tooManyFiles: .init(title: "Not sent, too many files", detail: nil)
        case .namesTooLong: .init(title: "Not sent, names too long", detail: "Use shorter names or fewer folders inside each other.")
        }
    }

    /// Why a folder can't be packed.
    init?(_ error: any Error) {
        switch error {
        case BoundError.Unreadable: self = .unreadable
        case BoundError.TooManyItems: self = .tooManyFiles
        case BoundError.PathTooLong: self = .namesTooLong
        default: return nil
        }
    }
}

extension PickedFile {
    /// Takes over a file that was only lent, by copying it.
    static func copy(_ file: URL) throws -> URL {
        let folder = URL.temporaryDirectory.appending(path: "Picked-\(UUID().uuidString)")
        let attributes: [FileAttributeKey: Any] = [.protectionKey: FileProtectionType.completeUnlessOpen]
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true, attributes: attributes)
        let copy = folder.appending(path: file.lastPathComponent)
        try FileManager.default.copyItem(at: file, to: copy)
        return copy
    }

    /// For what `copy` made.
    static func copied(_ url: URL) async throws(PickFailure) -> PickedFile {
        try await make(url) { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
    }

    /// For a file that someone chose, and that stays where it is.
    static func chosen(_ url: URL) async throws(PickFailure) -> PickedFile {
        let isScoped = url.startAccessingSecurityScopedResource()
        #if os(iOS)
        guard isScoped else { throw .unreadable }
        #endif
        return try await make(url) { if isScoped { url.stopAccessingSecurityScopedResource() } }
    }

    private static func make(_ url: URL, letGo: @escaping @Sendable () -> Void) async throws(PickFailure) -> PickedFile {
        if url.isFolder { return try await makeFolder(url, letGo: letGo) }
        let values = try? url.resourceValues(forKeys: [.fileSizeKey, .contentTypeKey])
        guard let size = values?.fileSize, FileManager.default.isReadableFile(atPath: url.path) else {
            letGo()
            throw .unreadable
        }
        return PickedFile(
            url: url, name: url.lastPathComponent, type: values?.contentType ?? .data, size: UInt64(size),
            thumbnail: await thumbnail(of: url), letGo: letGo
        )
    }

    /// Looks through a folder, or an app or document that's kept as one. It's packed when it's sent.
    private static func makeFolder(_ url: URL, letGo: @escaping @Sendable () -> Void) async throws(PickFailure) -> PickedFile {
        do {
            let folder = try await Task.detached(priority: .userInitiated) { try FolderToSend.find(path: url.path) }.value
            let info = folder.info()
            return PickedFile(url: url, name: info.name, type: .folder, size: info.size, thumbnail: nil, folder: folder, letGo: letGo)
        } catch {
            letGo()
            throw PickFailure(error) ?? .unreadable
        }
    }

    /// A small JPEG, without the location or anything else that the original says about itself.
    private static func thumbnail(of url: URL) async -> Data? {
        let request = QLThumbnailGenerator.Request(fileAt: url, size: CGSize(width: 160, height: 160), scale: 2, representationTypes: .thumbnail)
        guard let made = try? await QLThumbnailGenerator.shared.generateBestRepresentation(for: request) else { return nil }
        #if os(iOS)
        let jpeg: (Double) -> Data? = { made.uiImage.jpegData(compressionQuality: $0) }
        #else
        let picture = NSBitmapImageRep(cgImage: made.cgImage)
        let jpeg: (Double) -> Data? = { picture.representation(using: .jpeg, properties: [.compressionFactor: $0]) }
        #endif
        return [0.7, 0.4, 0.1].lazy.compactMap(jpeg).first { $0.count <= 64 * 1024 }
    }

    /// Deletes copies that a crash left behind.
    static func discardLeftovers() {
        let files = (try? FileManager.default.contentsOfDirectory(at: .temporaryDirectory, includingPropertiesForKeys: nil)) ?? []
        for file in files where file.lastPathComponent.hasPrefix("Picked-") { try? FileManager.default.removeItem(at: file) }
    }
}

extension URL {
    /// Also for an app, or a document that looks like one file.
    var isFolder: Bool { (try? resourceValues(forKeys: [.isDirectoryKey]))?.isDirectory == true }
}
