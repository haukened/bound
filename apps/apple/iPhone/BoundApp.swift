import SwiftUI

@main
struct BoundApp: App {
    var body: some Scene {
        WindowGroup {
            RootView { MainTabs(identity: $0) }
        }
    }
}

private struct MainTabs: View {
    let identity: Identity

    var body: some View {
        TabView {
            Tab("Home", systemImage: "house") { DeviceNavigation { HomeView(identity: identity) } }
            Tab("History", systemImage: "clock") { HistoryView() }
            Tab("You", systemImage: "person") { DeviceNavigation { YouView(identity: identity) } }
        }
    }
}

private struct HomeView: View {
    let identity: Identity
    @Environment(AppModel.self) private var model

    var body: some View {
        let others = identity.devices().filter { !$0.isThisDevice }
        Screen(others.isEmpty ? "No devices" : "Home") {
            ConflictCard(identity: identity)
            if !others.isEmpty { DeviceList(devices: others) }
            if !model.recoveryKeySaved { RecoveryKeyCard() }
        } buttons: {
            if others.isEmpty { AddDeviceButton() }
        }
    }
}

private struct HistoryView: View {
    var body: some View {
        Screen("No files") {} buttons: {}
    }
}

private struct YouView: View {
    let identity: Identity

    var body: some View {
        Screen("You") {
            VStack(alignment: .leading, spacing: Space.small) {
                Text("Devices").font(.title3.weight(.semibold)).accessibilityAddTraits(.isHeader)
                DeviceCards(identity: identity)
            }
        } buttons: { AddDeviceButton() }
    }
}
