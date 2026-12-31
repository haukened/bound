import SwiftUI
import UniformTypeIdentifiers

/// Files and folders that were picked, dropped or shared, until "Send to" is closed.
@MainActor @Observable
final class ToSend {
    struct Picked: Identifiable {
        let id = UUID()
        let files: [PickedFile]
        let receiver: Receiver?
    }

    /// The first is on screen. More can come from the Dock or another app meanwhile.
    private(set) var picked: [Picked] = []
    /// How often files are being looked at or copied right now.
    @ObservationIgnored private var adding = 0
    var isBusy: Bool { adding > 0 || !picked.isEmpty }

    @ObservationIgnored private let model: AppModel
    /// Opens Bound's window, or brings it to the front.
    @ObservationIgnored private let showWindow: () -> Void

    init(model: AppModel, showWindow: @escaping () -> Void) { (self.model, self.showWindow) = (model, showWindow) }

    /// Files from a file dialog, the Dock or the Share menu.
    func add(_ files: [URL], for receiver: Receiver? = nil) async {
        await add(files, for: receiver) { file throws(PickFailure) in
            // The Share menu's own copy goes once it's encrypted.
            file.isFromShareMenu ? try await PickedFile.copied(file) : try await PickedFile.chosen(file)
        }
    }

    /// Files that were dropped on the window.
    func add(_ items: [NSItemProvider]) async {
        await add(items, for: nil) { item throws(PickFailure) in
            guard let file = await FileFromApp(item) else { throw .unreadable }
            return file.isCopy ? try await PickedFile.copied(file.url) : try await PickedFile.chosen(file.url)
        }
    }

    /// "Send to" was closed.
    func finish(_ id: UUID) {
        guard let place = picked.firstIndex(where: { $0.id == id }) else { return }
        for file in picked.remove(at: place).files { file.discard() }
    }

    private func add<Item>(_ items: [Item], for receiver: Receiver?, pick: @MainActor (Item) async throws(PickFailure) -> PickedFile) async {
        guard !items.isEmpty else { return }
        adding += 1
        defer { adding -= 1 }
        showWindow()
        // Files can be what opened Bound.
        while case .loading = model.stage { try? await Task.sleep(for: .milliseconds(50)) }
        // All are looked at in any case, to let go of copies.
        var files: [PickedFile] = []
        var problem: AppModel.Problem?
        for item in items {
            do { files.append(try await pick(item)) } catch { problem = error.problem }
        }
        problem = whyNot ?? problem
        // Rather none than only some.
        guard problem == nil else {
            for file in files { file.discard() }
            return model.problem = problem
        }
        picked.append(Picked(files: files, receiver: receiver))
    }

    /// Why nothing can be sent now.
    private var whyNot: AppModel.Problem? {
        if case .failed = model.stage { return .init(title: "Bound can't open its data", detail: "Restart this Mac, then try again.") }
        guard case .ready(let identity) = model.stage, FolderInbox.settings.bool(forKey: FolderInbox.Setting.isChosen) else {
            return .init(title: "Not set up", detail: "Set up this Mac, then try again.")
        }
        if identity.devices().count < 2, !model.canSend { return .init(title: "No devices", detail: "Add a device, then try again.") }
        if !model.canSend { return .init(title: "Sending is turned off", detail: "Change it on another of your devices.") }
        if model.isInConflict { return .init(title: "Sending paused", detail: "Your devices changed twice.") }
        return nil
    }
}

private extension URL {
    /// Whether Bound's share extension made it, for want of an original.
    var isFromShareMenu: Bool {
        path.contains("/Containers/\(Bundle.main.bundleIdentifier ?? "").share-mac/Data/tmp/")
            && deletingLastPathComponent().lastPathComponent.hasPrefix(FileFromApp.folderPrefix)
    }
}

/// Takes files that are dropped on it, and shows "Send to".
struct SendArea<Content: View>: View {
    let identity: Identity
    @ViewBuilder let content: Content
    @Environment(ToSend.self) private var toSend
    @State private var isOver = false

    var body: some View {
        let shown = toSend.picked.first
        content
            .overlay { if isOver { DropHint() } }
            .onDrop(of: [.fileURL, .image, .movie, .audio, .pdf], isTargeted: $isOver) { items in
                Task { await toSend.add(items) }
                return true
            }
            .sheet(item: Binding(get: { shown }, set: { if $0 == nil, let shown { toSend.finish(shown.id) } })) { picked in
                SendView(files: picked.files, identity: identity, first: picked.receiver) { toSend.finish(picked.id) }
                    .frame(width: 480, height: 480)
            }
    }
}

struct DropHint: View {
    var body: some View {
        Text("Drop to send")
            .font(.title.bold())
            .foregroundStyle(Color.boundText)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Color.boundBackground.opacity(0.9))
            .overlay { RoundedRectangle(cornerRadius: Space.corner).strokeBorder(Color.boundLink, lineWidth: 2).padding(Space.medium) }
    }
}
