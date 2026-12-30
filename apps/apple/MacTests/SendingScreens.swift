import SwiftUI
@testable import Bound

/// What `SendingTests` takes pictures of.
extension SendingTests {
    var sheet: CGSize { CGSize(width: 480, height: 480) }
    var identity: Identity {
        guard case .ready(let identity) = model.stage else { preconditionFailure() }
        return identity
    }

    var listed: [(String, AnyView, CGSize)] {
        [
            ("files", AnyView(NavigationStack { FilesView(identity: identity) }), CGSize(width: 640, height: 560)),
            ("menu", AnyView(MenuView(model: model)), CGSize(width: 360, height: 300)),
            ("settings", AnyView(NavigationStack { SettingsView() }), CGSize(width: 640, height: 640)),
        ]
    }

    func screen(_ files: [PickedFile]) -> AnyView { AnyView(SendView(files: files, identity: identity) {}) }

    func fileScreen(_ name: String) -> AnyView {
        AnyView(NavigationStack { FileView(id: model.files.all.first { $0.isSending && $0.name == name }!.key, identity: identity) })
    }
}
