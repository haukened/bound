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
    /// What's on its way from Photos or Files. From iCloud, that can take a while.
    @State private var loading: Task<Void, Never>?
    @State private var isPhoto = false
    /// Long enough to say so.
    @State private var isSlow = false

    var body: some View {
        VStack(spacing: Space.small) {
            if isSlow {
                HStack(spacing: Space.small) {
                    ProgressView().accessibilityHidden(true)
                    Text(isPhoto ? "Getting photo" : "Getting file").foregroundStyle(Color.boundTextSecondary)
                }
                Button("Cancel", action: cancel).buttonStyle(.boundSoft)
            } else {
                Menu {
                    Button("Photo", systemImage: "photo") { picksPhoto = true }
                    Button("File", systemImage: "doc") { (picksFolder, picksFile) = (false, true) }
                    Button("Folder", systemImage: "folder") { (picksFolder, picksFile) = (true, true) }
                } label: {
                    Text(title)
                }
                .menuStyle(.button)
                .buttonStyle(isMain ? .boundMain : .boundSoft)
                .disabled(loading != nil || model.isInConflict)
            }
        }
        // "Current" is the original, not a copy that's easier to open elsewhere.
        .photosPicker(isPresented: $picksPhoto, selection: $photo, preferredItemEncoding: .current)
        .fileImporter(isPresented: $picksFile, allowedContentTypes: [picksFolder ? .folder : .item]) { result in
            if case .success(let url) = result { open { try await PickedFile.chosen(url) } }
        }
        .onChange(of: photo) {
            guard let item = photo else { return }
            open(isPhoto: true) {
                // Not before: iOS could end the picker while it still copies.
                defer { if photo == item { photo = nil } }
                return try await load(item)
            }
        }
        .sheet(item: $picked, onDismiss: {
            last?.discard()
            closed()
        }) { file in
            SendView(files: [file], identity: identity, first: receiver) { picked = nil }
        }
    }

    #if DEBUG
    private static var isMissing = false
    #endif

    private func load(_ item: PhotosPickerItem) async throws -> PickedFile {
        #if DEBUG
        // The first photo never comes.
        if ProcessInfo.processInfo.environment["BOUND_TEST_NO_PHOTO"] != nil, !Self.isMissing {
            Self.isMissing = true
            await withUnsafeContinuation { (_: UnsafeContinuation<Void, Never>) in }
        }
        #endif
        guard let file = try await item.loadTransferable(type: LibraryFile.self) else { throw PickFailure.unreadable }
        return try await PickedFile.copied(file.url)
    }

    private func open(isPhoto: Bool = false, _ load: @escaping () async throws -> PickedFile) {
        self.isPhoto = isPhoto
        loading = Task {
            let clock = Task {
                try await Task.sleep(for: .seconds(1))
                isSlow = true
            }
            defer { clock.cancel() }
            do {
                let file = try await load()
                // Cancelled in the meantime, so another can be on its way.
                guard !Task.isCancelled else { return file.discard() }
                (picked, last) = (file, file)
            } catch {
                guard !Task.isCancelled else { return }
                model.files.problem = (error as? PickFailure ?? .unreadable).problem
            }
            (loading, isSlow) = (nil, false)
        }
    }

    /// Works even if the system never answers.
    private func cancel() {
        loading?.cancel()
        (loading, isSlow, photo) = (nil, false, nil)
    }
}
