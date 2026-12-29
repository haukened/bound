import CoreTransferable
import PhotosUI
import QuickLookThumbnailing
import SwiftUI
import UniformTypeIdentifiers

/// A photo or video as the library has it. It's copied, because the original is only lent.
private struct LibraryFile: Transferable {
    let url: URL

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .image) { try LibraryFile(copying: $0.file) }
        FileRepresentation(importedContentType: .movie) { try LibraryFile(copying: $0.file) }
    }

    private init(copying file: URL) throws {
        let folder = URL.temporaryDirectory.appending(path: "Picked-\(UUID().uuidString)")
        let attributes: [FileAttributeKey: Any] = [.protectionKey: FileProtectionType.completeUnlessOpen]
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true, attributes: attributes)
        url = folder.appending(path: file.lastPathComponent)
        try FileManager.default.copyItem(at: file, to: url)
    }
}

extension PickedFile {
    static func from(_ item: PhotosPickerItem) async -> PickedFile? {
        guard let url = try? await item.loadTransferable(type: LibraryFile.self)?.url else { return nil }
        return await make(url) { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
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

/// "Send": picks a photo or a file, then opens "Send to".
struct SendButton: View {
    let identity: Identity
    /// Already chosen in "Send to", if the owner started from it.
    var device: DeviceInfo?
    var isMain = true
    @Environment(AppModel.self) private var model
    @State private var picksPhoto = false
    @State private var picksFile = false
    @State private var photo: PhotosPickerItem?
    @State private var picked: PickedFile?
    /// Still known when the sheet has closed.
    @State private var last: PickedFile?
    @State private var isLoading = false

    var body: some View {
        Menu {
            Button("Photo", systemImage: "photo") { picksPhoto = true }
            Button("File", systemImage: "doc") { picksFile = true }
        } label: {
            Text("Send")
        }
        .menuStyle(.button)
        .buttonStyle(.boundMain)
        .disabled(isLoading || model.isInConflict)
        // "Current" is the original, not a copy that's easier to open elsewhere.
        .photosPicker(isPresented: $picksPhoto, selection: $photo, preferredItemEncoding: .current)
        .fileImporter(isPresented: $picksFile, allowedContentTypes: [.item]) { result in
            if case .success(let url) = result { Task { await open { await PickedFile.chosen(url) } } }
        }
        .onChange(of: photo) {
            guard let item = photo else { return }
            photo = nil
            Task { await open { await PickedFile.from(item) } }
        }
        .sheet(item: $picked, onDismiss: { last?.discard() }) { SendView(file: $0, identity: identity, first: device) }
    }

    private func open(_ load: () async -> PickedFile?) async {
        isLoading = true
        defer { isLoading = false }
        picked = await load()
        last = picked
        if picked == nil { model.files.problem = .init(title: "Not sent, file can't be read", detail: nil) }
    }
}
