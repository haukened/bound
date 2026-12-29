import QuickLookThumbnailing
import UIKit
import UniformTypeIdentifiers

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
    static func copied(_ url: URL) async -> PickedFile? {
        await make(url) { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
    }

    /// For a file that someone chose in Files.
    static func chosen(_ url: URL) async -> PickedFile? {
        guard url.startAccessingSecurityScopedResource() else { return nil }
        return await make(url) { url.stopAccessingSecurityScopedResource() }
    }

    private static func make(_ url: URL, letGo: @escaping @Sendable () -> Void) async -> PickedFile? {
        let values = try? url.resourceValues(forKeys: [.fileSizeKey, .contentTypeKey, .isDirectoryKey])
        guard let size = values?.fileSize, values?.isDirectory != true else {
            letGo()
            return nil
        }
        return PickedFile(
            url: url, name: url.lastPathComponent, type: values?.contentType ?? .data, size: UInt64(size),
            thumbnail: await thumbnail(of: url), letGo: letGo
        )
    }

    /// A small JPEG, without the location or anything else that the original says about itself.
    private static func thumbnail(of url: URL) async -> Data? {
        let request = QLThumbnailGenerator.Request(fileAt: url, size: CGSize(width: 160, height: 160), scale: 2, representationTypes: .thumbnail)
        guard let made = try? await QLThumbnailGenerator.shared.generateBestRepresentation(for: request) else { return nil }
        return [0.7, 0.4, 0.1].lazy.compactMap { made.uiImage.jpegData(compressionQuality: $0) }.first { $0.count <= 64 * 1024 }
    }

    /// Deletes copies that a crash left behind.
    static func discardLeftovers() {
        let files = (try? FileManager.default.contentsOfDirectory(at: .temporaryDirectory, includingPropertiesForKeys: nil)) ?? []
        for file in files where file.lastPathComponent.hasPrefix("Picked-") { try? FileManager.default.removeItem(at: file) }
    }
}
