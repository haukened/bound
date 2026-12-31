import CoreTransferable
import PhotosUI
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
        url = try PickedFile.copy(file)
    }
}

/// "Send": picks a photo, a file or a folder, then opens "Send to".
struct SendButton: View {
    let identity: Identity
    /// Already chosen in "Send to", if the owner started from it.
    var receiver: Receiver?
    var title = "Send"
    var isMain = true
    /// "Send to" was closed.
    var closed: () -> Void = {}
    @Environment(AppModel.self) private var model
    @State private var picksPhoto = false
    @State private var picksFile = false
    /// Otherwise a file.
    @State private var picksFolder = false
    @State private var photo: PhotosPickerItem?
    @State private var picked: PickedFile?
    /// Still known when the sheet has closed.
    @State private var last: PickedFile?
    @State private var isLoading = false

    var body: some View {
        Menu {
            Button("Photo", systemImage: "photo") { picksPhoto = true }
            Button("File", systemImage: "doc") { (picksFolder, picksFile) = (false, true) }
            Button("Folder", systemImage: "folder") { (picksFolder, picksFile) = (true, true) }
        } label: {
            Text(title)
        }
        .menuStyle(.button)
        .buttonStyle(isMain ? .boundMain : .boundSoft)
        .disabled(isLoading || model.isInConflict)
        // "Current" is the original, not a copy that's easier to open elsewhere.
        .photosPicker(isPresented: $picksPhoto, selection: $photo, preferredItemEncoding: .current)
        .fileImporter(isPresented: $picksFile, allowedContentTypes: [picksFolder ? .folder : .item]) { result in
            if case .success(let url) = result { Task { await open { try await PickedFile.chosen(url) } } }
        }
        .onChange(of: photo) {
            guard let item = photo else { return }
            photo = nil
            Task { await open { try await load(item) } }
        }
        .sheet(item: $picked, onDismiss: {
            last?.discard()
            closed()
        }) { file in
            SendView(files: [file], identity: identity, first: receiver) { picked = nil }
        }
    }

    private func load(_ item: PhotosPickerItem) async throws -> PickedFile {
        guard let file = try await item.loadTransferable(type: LibraryFile.self) else { throw PickFailure.unreadable }
        return try await PickedFile.copied(file.url)
    }

    private func open(_ load: () async throws -> PickedFile) async {
        isLoading = true
        defer { isLoading = false }
        do {
            picked = try await load()
            last = picked
        } catch {
            model.files.problem = (error as? PickFailure ?? .unreadable).problem
        }
    }
}
