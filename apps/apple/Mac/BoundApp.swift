import SwiftUI

@main
struct BoundApp: App {
    var body: some Scene {
        Window("Bound", id: "main") {
            RootView { identity in
                DeviceNavigation {
                    Screen("Devices") { DeviceCards(identity: identity) } buttons: { AddDeviceButton() }
                }
            }
            .frame(minWidth: 480, minHeight: 480)
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 640, height: 560)
    }
}
