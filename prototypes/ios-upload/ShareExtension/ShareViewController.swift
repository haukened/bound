import SwiftUI
import UIKit
import UniformTypeIdentifiers

@objc(ShareViewController)
final class ShareViewController: UIViewController {
    private let model = ShareModel()

    override func viewDidLoad() {
        super.viewDidLoad()
        Log.add("share_opened", ["free_memory": "\(os_proc_available_memory())"])
        let host = UIHostingController(rootView: ShareView(model: model) { [weak self] in
            Log.add("share_closed")
            self?.extensionContext?.completeRequest(returningItems: nil)
        })
        addChild(host)
        host.view.frame = view.bounds
        host.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(host.view)
        host.didMove(toParent: self)
        let items = (extensionContext?.inputItems as? [NSExtensionItem])?.flatMap { $0.attachments ?? [] } ?? []
        model.run(items)
    }

    override func didReceiveMemoryWarning() {
        super.didReceiveMemoryWarning()
        Log.add("memory_warning", ["free_memory": "\(os_proc_available_memory())"])
    }
}

@MainActor @Observable
final class ShareModel {
    var progress = 0.0
    var message = "Preparing…"
    var finished = false

    func run(_ providers: [NSItemProvider]) {
        guard Settings.ready else {
            message = Uploader.StartError.notSetUp.localizedDescription
            finished = true
            return
        }
        Task {
            var queued = 0, problem: String?
            for p in providers {
                do {
                    let t = try await load(p)
                    try await Uploader.shared.start(t, delay: Settings.delaySeconds)
                    queued += 1
                } catch {
                    Log.add("share_failed", ["error": "\((error as NSError).domain) \((error as NSError).code)"])
                    problem = error.localizedDescription
                }
            }
            let files = queued == 1 ? "1 file" : "\(queued) files"
            if queued == 0 {
                message = problem ?? "Nothing to upload. Share a photo, video or file."
            } else {
                let delay = Settings.delaySeconds
                message = delay > 0
                    ? "\(files) scheduled to upload after \(Date.now.addingTimeInterval(Double(delay)).formatted(date: .omitted, time: .standard))."
                    : "Uploading \(files)."
                message += " You can close this and lock your phone. Keep it turned on, and don't close Bound Upload Test in the App Switcher."
                if let problem { message += "\n\n\(providers.count - queued) couldn't be prepared: \(problem)" }
            }
            finished = true
        }
    }

    private func load(_ p: NSItemProvider) async throws -> Transfer {
        guard let type = p.registeredTypeIdentifiers.first(where: { UTType($0)?.conforms(to: .data) == true }) else {
            throw CocoaError(.fileReadUnsupportedScheme)
        }
        Log.add("share_item", ["types": p.registeredTypeIdentifiers.joined(separator: ",")])
        return try await withCheckedThrowingContinuation { done in
            // The file is only valid inside this callback, so it is split here.
            _ = p.loadFileRepresentation(forTypeIdentifier: type) { url, error in
                guard let url else { return done.resume(throwing: error ?? CocoaError(.fileReadUnknown)) }
                done.resume(with: Result {
                    try prepare(file: url, name: url.lastPathComponent, type: type) { value in
                        Task { @MainActor in self.progress = value }
                    }
                })
            }
        }
    }
}

struct ShareView: View {
    let model: ShareModel
    let close: () -> Void

    var body: some View {
        VStack(spacing: 24) {
            Text("Bound Upload Test").font(.headline)
            if !model.finished { ProgressView(value: model.progress) }
            Text(model.message).multilineTextAlignment(.center)
            Button("Close", action: close).buttonStyle(.borderedProminent).disabled(!model.finished)
        }
        .padding(32)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(.background)
    }
}
