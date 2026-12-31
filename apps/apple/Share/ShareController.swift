import SwiftUI
import UniformTypeIdentifiers

/// Bound in the share sheet.
@objc(ShareController)
final class ShareController: UIViewController {
    override func viewDidLoad() {
        super.viewDidLoad()
        let items = (extensionContext?.inputItems as? [NSExtensionItem])?.flatMap { $0.attachments ?? [] } ?? []
        let model = AppModel()
        let host = UIHostingController(rootView: ShareView(model: model, items: items) { [weak self] in
            Task {
                // iOS goes on with it from here.
                await model.handOver()
                // Lets a file that's going directly finish, if iOS allows.
                Task { await model.moved(toBackground: true) }
                self?.extensionContext?.completeRequest(returningItems: nil)
            }
        })
        addChild(host)
        host.view.frame = view.bounds
        host.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(host.view)
        host.didMove(toParent: self)
    }
}

private struct ShareView: View {
    let model: AppModel
    let items: [NSItemProvider]
    let close: () -> Void
    @State private var files: [PickedFile]?
    @State private var hasFolder = false

    var body: some View {
        Group {
            switch model.stage {
            case .loading: Color.boundBackground
            case .new, .removed: message("Not set up", "Open Bound to set up this iPhone.")
            case .failed: message("Bound can't open its data", "Restart this iPhone, then try again.")
            case .ready(let identity):
                if model.deletion != nil {
                    message("Sending paused", "Open Bound to go on.")
                } else if identity.devices().count < 2, !model.canSend {
                    message("No devices", "Open Bound to add a device.")
                } else if !model.canSend {
                    message("Sending is turned off", "Change it on another of your devices.")
                } else if model.isInConflict {
                    message("Sending paused", "Open Bound to go on.")
                } else if hasFolder {
                    message("Not sent, folders can't be sent", nil)
                } else if let files {
                    // Rather none than only some, without saying so.
                    if files.count == items.count, !files.isEmpty {
                        SendView(files: files, identity: identity, close: finish)
                    } else {
                        message("Not sent, file can't be read", nil)
                    }
                } else {
                    Color.boundBackground
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.boundBackground)
        .tint(.boundLink)
        .environment(model)
        .task {
            PickedFile.discardLeftovers()
            await model.loadOnce()
            var loaded: [PickedFile] = []
            for item in items where await isFolder(item) { return hasFolder = true }
            for item in items { if let file = await load(item) { loaded.append(file) } }
            files = loaded
        }
    }

    private func finish() {
        for file in files ?? [] { file.discard() }
        close()
    }

    private func message(_ title: String, _ detail: String?) -> some View {
        Screen(title) {
            if let detail { Text(detail) }
        } buttons: {
            Button("Close", action: finish).buttonStyle(.boundMain)
        }
    }

    /// The Files app only says where a folder is.
    private func isFolder(_ item: NSItemProvider) async -> Bool {
        if item.registeredContentTypes.contains(where: { $0.conforms(to: .directory) }) { return true }
        guard type(of: item) == nil, item.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) else { return false }
        return await withCheckedContinuation { done in
            _ = item.loadObject(ofClass: URL.self) { url, _ in
                let isDirectory = (try? url?.resourceValues(forKeys: [.isDirectoryKey]))?.isDirectory
                done.resume(returning: url?.hasDirectoryPath == true || isDirectory == true)
            }
        }
    }

    /// Where something is isn't its content.
    private func type(of item: NSItemProvider) -> UTType? {
        item.registeredContentTypes.first { $0.conforms(to: .data) && !$0.conforms(to: .url) }
    }

    /// The original, as the other app has it.
    private func load(_ item: NSItemProvider) async -> PickedFile? {
        guard let type = type(of: item) else { return nil }
        let copy: URL? = await withCheckedContinuation { done in
            _ = item.loadFileRepresentation(for: type) { file, _, _ in done.resume(returning: file.flatMap { try? PickedFile.copy($0) }) }
        }
        guard let copy else { return nil }
        return try? await PickedFile.copied(copy)
    }
}
