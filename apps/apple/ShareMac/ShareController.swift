import AppKit
import SwiftUI

/// Bound in the Mac's Share menu. It passes the files to Bound, which has the keys and shows "Send to".
@objc(ShareController)
final class ShareController: NSViewController {
    override func loadView() {
        view = NSHostingView(rootView: Text("Opening Bound").padding(32))
        discardLeftovers()
        let items = (extensionContext?.inputItems as? [NSExtensionItem])?.flatMap { $0.attachments ?? [] } ?? []
        Task { await handOver(items) }
    }

    private func handOver(_ items: [NSItemProvider]) async {
        var files: [URL] = []
        for item in items { if let file = await FileFromApp(item) { files.append(file.url) } }
        // Rather none than only some, without saying so.
        guard !files.isEmpty, files.count == items.count else { return fail("Not sent, file can't be read") }
        let scoped = files.filter { $0.startAccessingSecurityScopedResource() }
        defer { for file in scoped { file.stopAccessingSecurityScopedResource() } }
        // This is in Bound.app/Contents/PlugIns. macOS lets the app that it opens a file with read that file.
        let app = Bundle.main.bundleURL.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        do {
            _ = try await NSWorkspace.shared.open(files, withApplicationAt: app, configuration: NSWorkspace.OpenConfiguration())
            extensionContext?.completeRequest(returningItems: nil)
        } catch {
            fail("Not sent, Bound can't be opened")
        }
    }

    private func fail(_ title: String) {
        view = NSHostingView(rootView: VStack(spacing: 16) {
            Text(title).font(.headline)
            Button("Close") { [weak self] in self?.extensionContext?.completeRequest(returningItems: nil) }.keyboardShortcut(.defaultAction)
        }.padding(32))
    }

    /// Bound deletes a copy once it has encrypted it. This is for those that it never got to.
    private func discardLeftovers() {
        let files = (try? FileManager.default.contentsOfDirectory(at: .temporaryDirectory, includingPropertiesForKeys: [.creationDateKey])) ?? []
        for file in files where file.lastPathComponent.hasPrefix(FileFromApp.folderPrefix) {
            let made = (try? file.resourceValues(forKeys: [.creationDateKey]))?.creationDate
            if made.map({ $0 < .now - 3600 }) ?? true { try? FileManager.default.removeItem(at: file) }
        }
    }
}
