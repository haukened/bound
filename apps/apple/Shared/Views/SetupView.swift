import SwiftUI

/// The first launch: the logo, then a name for this device.
struct SetupView: View {
    @State private var naming = false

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
                Button("Set up") { naming = true }
                    .buttonStyle(.boundMain)
                    .keyboardShortcut(.defaultAction)
            }
            .navigationDestination(isPresented: $naming) { NameView() }
        }
    }
}

private struct NameView: View {
    @Environment(AppModel.self) private var model
    @State private var name = "My \(deviceKind)"

    var body: some View {
        Screen("Name this \(deviceKind)") {
            Field(label: "Name", text: $name)
                .onSubmit(create)
        } buttons: {
            Button("Continue", action: create)
                .buttonStyle(.boundMain)
                .keyboardShortcut(.defaultAction)
                .disabled(!canCreate)
        }
    }

    private var canCreate: Bool { isUsableName(name: name) && !model.busy }

    private func create() {
        guard canCreate else { return }
        Task { await model.create(named: name) }
    }
}
