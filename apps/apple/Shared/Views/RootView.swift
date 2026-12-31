import SwiftUI

/// Chooses what to show, and is the same on iPhone and Mac.
struct RootView<Main: View>: View {
    let model: AppModel
    @ViewBuilder let main: (Identity) -> Main

    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        Group {
            if let pairing = model.pairing { PairingView(pairing: pairing) } else if model.asksOwnName { OwnNameView(isFirst: true) } else { screen }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.boundBackground)
        .tint(.boundLink)
        .environment(model)
        .task { await model.loadOnce() }
        #if os(iOS)
        .onChange(of: scenePhase) {
            if scenePhase != .inactive { Task { await model.moved(toBackground: scenePhase == .background) } }
        }
        #endif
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
            if let deletion = model.deletion {
                DeletionView(deletion: deletion)
            } else if let words = model.words {
                RecoveryKeyView(words: words, identityID: identity.id())
            } else if model.people?.needsCheck == true {
                CheckPeopleView()
            } else if model.hasRecovered, model.busy {
                Screen("Recovering") { ProgressView().accessibilityHidden(true) } buttons: {}
            } else if model.hasRecovered {
                Screen("Recovered") {
                    Text("Files that were waiting are gone. Send them again.")
                } buttons: {
                    Button("Done") { model.finishRecovery() }.buttonStyle(.boundMain).keyboardShortcut(.defaultAction)
                }
            } else if model.offersRelay {
                OfferRelayView()
            } else if let added = model.justAdded {
                ReplacedView(added: added, identity: identity)
            } else if let added = model.addedPerson {
                AddedPersonView(added: added)
            } else {
                main(identity)
            }
        case .removed:
            Screen("This \(deviceKind) was removed") {
                Text("Another of your devices removed it.")
            } buttons: {
                Button("Start again") { model.startOver() }.buttonStyle(.boundMain)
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

/// Offers to remove the device that a new one took the place of.
private struct ReplacedView: View {
    let added: DeviceInfo
    let identity: Identity
    @Environment(AppModel.self) private var model
    @State private var toRemove: DeviceInfo?

    var body: some View {
        Screen("\(added.shownName) added", subtitle: "Did it replace one of these?") {
            Card {
                ForEach(identity.devices().filter { !$0.isThisDevice && $0.id != added.id }, id: \.id) { device in
                    Button { toRemove = device } label: { Row(title: device.shownName, value: "Remove", removes: true) {} }.buttonStyle(.plain)
                }
            }
            .disabled(model.busy)
        } buttons: {
            Button("Keep all") { model.finishAdding() }.buttonStyle(.boundMain).keyboardShortcut(.defaultAction)
        }
        .alert("Remove \(toRemove?.shownName ?? "")?", isPresented: Binding(get: { toRemove != nil }, set: { if !$0 { toRemove = nil } }), presenting: toRemove) { device in
            Button("Cancel", role: .cancel) {}
            Button("Remove", role: .destructive) {
                Task { if await model.remove(device) { model.finishAdding() } }
            }
        } message: { _ in
            Text("Files it already saved stay on it.")
        }
    }
}

/// This device, then the owner's others, then the recovery key.
struct DeviceCards: View {
    let identity: Identity

    var body: some View {
        ConflictCard(identity: identity)
        DeviceList(devices: identity.devices())
        RecoveryKeyCard()
    }
}

/// One card with a row for each device. Needs `DeviceNavigation` around it.
struct DeviceList: View {
    let devices: [DeviceInfo]
    @Environment(AppModel.self) private var model
    @Environment(\.openURL) private var openURL

    var body: some View {
        Card {
            ForEach(devices, id: \.id) { device in
                if device.isThisDevice {
                    Row(title: "This \(deviceKind)", detail: detail(of: device), symbol: device.symbol) {}
                        .accessibilityElement(children: .combine)
                } else {
                    NavigationLink(value: device) {
                        Row(title: device.shownName, detail: detail(of: device), value: model.nearby.devices.contains(device.id) ? "Nearby" : nil, symbol: device.symbol) { Chevron() }
                    }
                    .buttonStyle(.plain)
                }
            }
        }
        if !model.nearby.isAllowed {
            Card {
                Button {
                    openURL(localNetworkSettings)
                } label: {
                    Row(title: "Local Network is off", detail: "Bound can't find your devices.", value: "Settings") {}
                }
                .buttonStyle(.plain)
            }
        }
    }

    private func detail(of device: DeviceInfo) -> String? {
        device.mayMissARemoval || model.people?.devicesNotUpdated.contains(device.id) == true ? "Not updated" : device.inHardware ? nil : "Software keys"
    }
}

/// Opens "Add a device".
struct AddDeviceButton: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if case .ready(let identity) = model.stage, identity.canChangeDevices() {
            Button("Add a device") { model.addDevice() }.buttonStyle(.boundMain)
        }
    }
}

/// Whether the recovery key is saved. If it isn't, it opens the words.
struct RecoveryKeyCard: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        Card {
            if model.recoveryKeySaved {
                NavigationLink {
                    ReplaceKeyView()
                } label: {
                    Row(title: "Recovery key", value: "Saved") { Chevron() }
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
