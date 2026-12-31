import Foundation
import UniformTypeIdentifiers

/// A file or folder that another app dropped or shared. The share extension uses this too.
@MainActor
struct FileFromApp {
    let url: URL
    /// Whether it's a copy in a folder of its own, because the other app has no file of it.
    let isCopy: Bool
    nonisolated static let folderPrefix = "Picked-"

    init?(_ item: NSItemProvider) async {
        if let original = await Self.original(of: item) {
            (url, isCopy) = (original, false)
        } else if let copy = await Self.copy(of: item) {
            (url, isCopy) = (copy, true)
        } else {
            return nil
        }
    }

    private static func original(of item: NSItemProvider) async -> URL? {
        guard item.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) else { return nil }
        return await withCheckedContinuation { done in
            _ = item.loadObject(ofClass: URL.self) { url, _ in done.resume(returning: url?.isFileURL == true ? url : nil) }
        }
    }

    private static func copy(of item: NSItemProvider) async -> URL? {
        guard let type = item.registeredContentTypes.first(where: { $0.conforms(to: .data) && !$0.conforms(to: .url) }) else { return nil }
        return await withCheckedContinuation { done in
            _ = item.loadFileRepresentation(for: type) { file, _, _ in
                // It's only lent until this returns.
                done.resume(returning: file.flatMap { file in
                    // A folder is only sent from where it is.
                    if (try? file.resourceValues(forKeys: [.isDirectoryKey]))?.isDirectory == true { return nil }
                    let folder = URL.temporaryDirectory.appending(path: folderPrefix + UUID().uuidString)
                    let copy = folder.appending(path: file.lastPathComponent)
                    try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                    return (try? FileManager.default.copyItem(at: file, to: copy)).map { copy }
                })
            }
        }
    }
}
