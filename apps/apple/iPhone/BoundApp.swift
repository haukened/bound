import SwiftUI

@main
struct BoundApp: App {
    @State private var model = AppModel()

    init() { PickedFile.discardLeftovers() }

    var body: some Scene {
        WindowGroup {
            RootView(model: model) { MainTabs(identity: $0) }
        }
    }
}

private struct MainTabs: View {
    let identity: Identity

    var body: some View {
        TabView {
            Tab("Home", systemImage: "house") { DeviceNavigation { HomeView(identity: identity) } }
            Tab("History", systemImage: "clock") { DeviceNavigation { HistoryView(identity: identity) } }
            Tab("You", systemImage: "person") { DeviceNavigation { YouView(identity: identity) } }
        }
    }
}

private struct HomeView: View {
    let identity: Identity
    @Environment(AppModel.self) private var model

    var body: some View {
        let others = identity.devices().filter { !$0.isThisDevice }
        let nearby = others.filter { model.nearby.devices.contains($0.id) }
        Screen(others.isEmpty ? "No devices" : "Home") {
            ConflictCard(identity: identity)
            if !others.isEmpty {
                VStack(alignment: .leading, spacing: Space.small) {
                    Text(nearby.isEmpty ? "Devices" : "Nearby").font(.title3.weight(.semibold)).accessibilityAddTraits(.isHeader)
                    DeviceList(devices: nearby.isEmpty ? others : nearby)
                }
            }
            if !model.files.all.isEmpty { FileList(title: "Recent", files: Array(model.files.all.prefix(5)), identity: identity) }
            if !model.recoveryKeySaved { RecoveryKeyCard() }
        } buttons: {
            if others.isEmpty { AddDeviceButton() } else { SendButton(identity: identity) }
        }
        .filesProblem(model.files)
    }
}

private struct YouView: View {
    let identity: Identity

    var body: some View {
        Screen("You") {
            VStack(alignment: .leading, spacing: Space.small) {
                Text("Devices").font(.title3.weight(.semibold)).accessibilityAddTraits(.isHeader)
                DeviceCards(identity: identity)
                RelayCard()
                Card {
                    NavigationLink { SettingsView() } label: { Row(title: "Settings") { Chevron() } }.buttonStyle(.plain)
                }
            }
        } buttons: { AddDeviceButton() }
    }
}
