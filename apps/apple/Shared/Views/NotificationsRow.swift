import SwiftUI
import UserNotifications

/// Turns notifications on and off, and leads to the system's settings if they're off there.
struct NotificationsRow: View {
    @AppStorage private var isWanted: Bool
    @State private var isAllowed: Bool?
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.openURL) private var openURL

    #if os(macOS)
    private static let place = (name: "System Settings", url: "x-apple.systempreferences:com.apple.Notifications-Settings.extension")
    #else
    private static let place = (name: "iPhone Settings", url: UIApplication.openNotificationSettingsURLString)
    #endif

    init(setting: String, store: UserDefaults?) { _isWanted = AppStorage(wrappedValue: true, setting, store: store) }

    var body: some View {
        SwitchRow(
            title: "Notifications", detail: isAllowed == false ? "Turned off in \(Self.place.name)" : nil,
            isOn: Binding(get: { isWanted && isAllowed == true }, set: change)
        )
        .task(id: scenePhase) { await check() }
    }

    static func ask() async {
        _ = try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound])
    }

    private func check() async {
        let status = await UNUserNotificationCenter.current().notificationSettings().authorizationStatus
        isAllowed = status == .notDetermined ? nil : status != .denied
    }

    private func change(to isOn: Bool) {
        isWanted = isOn
        guard isOn else { return }
        Task {
            await Self.ask()
            await check()
            if isAllowed == false, let url = URL(string: Self.place.url) { openURL(url) }
        }
    }
}
