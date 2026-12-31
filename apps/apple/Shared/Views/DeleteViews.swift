import SwiftUI

/// Leads to deleting the owner's identity. Needs a `NavigationStack` around it.
struct DeleteIdentityCard: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if case .ready(let identity) = model.stage {
            Card {
                NavigationLink { DeleteIdentityView(identity: identity) } label: {
                    Row(title: "Delete my identity", removes: true) { Chevron() }
                }
                .buttonStyle(.plain)
            }
        }
    }
}

/// Says what goes and what stays, before the owner confirms it.
struct DeleteIdentityView: View {
    let identity: Identity
    @Environment(AppModel.self) private var model

    var body: some View {
        Screen("Delete your identity?", subtitle: "Nobody can undo this, not even with your recovery key.") {
            Card {
                row("On this \(deviceKind)", "Your keys, people, history and settings are deleted.")
                if model.relay.address != nil { row("At your relay", "Everything about you is deleted, also files that still wait.") }
                if hasOthers { row("Your other devices", "They have the same identity, so it ends for them too. Then delete it on each. To drop only one device, remove it instead.") }
            }
            Card {
                row("What stays", "Files saved \(savedPlace), and what people already have from you.")
            }
        } buttons: {
            Button("Delete") { Task { await model.deleteIdentity() } }.buttonStyle(.boundRemove).disabled(model.busy)
        }
    }

    private var hasOthers: Bool { identity.devices().contains { !$0.isThisDevice } }

    private var savedPlace: String {
        #if os(iOS)
        "to Photos or the Bound folder"
        #else
        "to your inbox folder"
        #endif
    }

    private func row(_ title: String, _ detail: String) -> some View { Row(title: title, detail: detail) {}.accessibilityElement(children: .combine) }
}

/// While the identity is being deleted, and if a relay couldn't do it.
struct DeletionView: View {
    let deletion: AppModel.Deletion
    @Environment(AppModel.self) private var model

    var body: some View {
        switch deletion {
        case .running: Screen("Deleting", subtitle: "Keep Bound open.") { ProgressView() } buttons: {}
        case .stopped(let left):
            Screen("Not deleted yet", subtitle: left.isEmpty ? "It didn't finish." : nil) {
                if !left.isEmpty {
                    Card {
                        ForEach(left, id: \.name) { relay in
                            Row(title: relay.name, detail: relay.why.text) {}.accessibilityElement(children: .combine)
                        }
                    }
                }
                Text("If you delete it only on this \(deviceKind), \(left.count > 1 ? "these relays keep" : "your relay may keep") your IDs and waiting files until the operator removes you.")
            } buttons: {
                Button("Try again") { Task { await model.deleteIdentity() } }.buttonStyle(.boundMain).keyboardShortcut(.defaultAction)
                Button("Delete only on this \(deviceKind)") { Task { await model.deleteOnlyHere() } }.buttonStyle(.boundRemove)
                Button("Cancel") { Task { await model.stopDeleting() } }.buttonStyle(.boundSoft).keyboardShortcut(.cancelAction)
            }
            .disabled(model.busy)
        }
    }
}

/// Says that the relay doesn't know the owner any more, most likely because of another device.
struct ForgottenCard: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if model.relay.status == .unknown {
            Card {
                NavigationLink { RelayView() } label: {
                    Row(title: "Your relay doesn't know you", detail: "Did you delete your identity on another device?") { Chevron() }
                }
                .buttonStyle(.plain)
            }
        }
    }
}

private extension NotDeleted {
    var text: String {
        switch self {
        case .offline: "Offline"
        case .wrongTime: "Clock is wrong"
        case .tooOld: "Relay too old"
        case .notAllowed: "Not allowed, use another device"
        }
    }
}
