import SwiftUI

/// The first launch: a new identity, or joining one that's on another device.
struct SetupView: View {
    @State private var naming: Purpose?

    fileprivate enum Purpose { case create, join }

    var body: some View {
        NavigationStack {
            Screen(nil) {
                Image(.wordmark)
                    .resizable()
                    .scaledToFit()
                    .frame(maxWidth: 220)
                    .accessibilityLabel("Bound")
                    .frame(maxWidth: .infinity)
                    .containerRelativeFrame(.vertical) { height, _ in height * 0.75 }
            } buttons: {
                Button("Set up") { naming = .create }
                    .buttonStyle(.boundMain)
                    .keyboardShortcut(.defaultAction)
                Button("Add this \(deviceKind)") { naming = .join }
                    .buttonStyle(.boundSoft)
            }
            .navigationDestination(item: $naming) { NameView(purpose: $0) }
        }
    }
}

private struct NameView: View {
    let purpose: SetupView.Purpose
    @Environment(AppModel.self) private var model
    @State private var name = "My \(deviceKind)"

    var body: some View {
        Screen("Name this \(deviceKind)") {
            Field(label: "Name", text: $name)
                .onSubmit(proceed)
        } buttons: {
            Button("Continue", action: proceed)
                .buttonStyle(.boundMain)
                .keyboardShortcut(.defaultAction)
                .disabled(!canProceed)
        }
    }

    private var canProceed: Bool { isUsableName(name: name) && !model.busy }

    private func proceed() {
        guard canProceed else { return }
        Task {
            switch purpose {
            case .create: await model.create(named: name)
            case .join: await model.join(named: name)
            }
        }
    }
}
