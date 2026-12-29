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
            Tab("Home", systemImage: "house") { HomeView(identity: identity) }
            Tab("History", systemImage: "clock") { HistoryView() }
            Tab("You", systemImage: "person") { YouView(identity: identity) }
        }
    }
}

private struct HomeView: View {
    let identity: Identity
    @Environment(AppModel.self) private var model

    var body: some View {
        Screen(identity.devices().count > 1 ? "Home" : "No devices") {
            if !model.recoveryKeySaved { RecoveryKeyCard() }
        } buttons: {}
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
        } buttons: {}
    }
}
