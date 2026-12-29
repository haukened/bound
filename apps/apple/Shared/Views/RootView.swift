import SwiftUI

/// Chooses what to show, and is the same on iPhone and Mac.
struct RootView<Main: View>: View {
    @ViewBuilder let main: (Identity) -> Main

    @State private var model = AppModel()

    var body: some View {
        @Bindable var model = model
        Group {
            if let pairing = model.pairing { PairingView(pairing: pairing) } else { screen }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.boundBackground)
        .tint(.boundLink)
        .environment(model)
        .task { await model.load() }
        .alert(
            model.problem?.title ?? "",
            isPresented: Binding(get: { model.problem != nil }, set: { if !$0 { model.problem = nil } }),
            presenting: model.problem
        ) { _ in
            Button("OK") {}
        } message: { problem in
            if let detail = problem.detail { Text(detail) }
        }
    }

    @ViewBuilder private var screen: some View {
        switch model.stage {
        case .loading: Color.boundBackground
        case .new: SetupView()
        case .ready(let identity):
            if let words = model.words {
                RecoveryKeyView(words: words, identityID: identity.id())
            } else {
                main(identity)
            }
        case .failed:
            Screen("Bound can't open its data") {
                Text("Restart this \(deviceKind), then try again.")
            } buttons: {
                Button("Retry") { Task { await model.load() } }.buttonStyle(.boundMain)
            }
        }
    }
}

/// This device, then the owner's others, then the recovery key.
struct DeviceCards: View {
    let identity: Identity

    var body: some View {
        DeviceList(devices: identity.devices())
        RecoveryKeyCard()
    }
}

/// One card with a row for each device. Needs `DeviceNavigation` around it.
struct DeviceList: View {
    let devices: [DeviceInfo]

    var body: some View {
        Card {
            ForEach(devices, id: \.id) { device in
                if device.isThisDevice {
                    Row(title: "This \(deviceKind)", detail: detail(of: device), symbol: symbol(for: device)) {}
                        .accessibilityElement(children: .combine)
                } else {
                    NavigationLink(value: device) {
                        Row(title: device.shownName, detail: detail(of: device), symbol: symbol(for: device)) { Chevron() }
                    }
                    .buttonStyle(.plain)
                }
            }
        }
    }

    private func detail(of device: DeviceInfo) -> String? { device.inHardware ? nil : "Software keys" }

    private func symbol(for device: DeviceInfo) -> String {
        #if os(iOS)
        device.isThisDevice ? "iphone" : "laptopcomputer"
        #else
        device.isThisDevice ? "laptopcomputer" : "iphone"
        #endif
    }
}

/// Opens "Add a device".
struct AddDeviceButton: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        Button("Add a device") { model.addDevice() }.buttonStyle(.boundMain)
    }
}

/// Whether the recovery key is saved. If it isn't, it opens the words.
struct RecoveryKeyCard: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        Card {
            if model.recoveryKeySaved {
                // Side by side, unless the text is so large that they need a line each.
                NavigationLink {
                    ReplaceKeyView()
                } label: {
                    Row(title: "Recovery key", detail: textSize.isAccessibilitySize ? "Saved" : nil) {
                        if !textSize.isAccessibilitySize {
                            Text("Saved").font(.subheadline).foregroundStyle(Color.boundTextSecondary)
                        }
                        Chevron()
                    }
                }
                .buttonStyle(.plain)
            } else {
                Button {
                    Task { await model.showWords() }
                } label: {
                    Row(title: "Recovery key not saved") { Chevron() }
                }
                .buttonStyle(.plain)
            }
        }
    }
}
