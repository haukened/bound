import SwiftUI

struct SettingsView: View {
    @AppStorage(Lifetime.setting, store: Lifetime.settings) private var lifetime = Lifetime.week
    @Environment(AppModel.self) private var model
    @AppStorage(CellularRule.setting, store: CellularRule.settings) private var cellular = CellularRule.upTo200MB

    var body: some View {
        Screen("Settings") {
            Card {
                LifetimeRow(title: "Files expire after", lifetime: $lifetime)
                Menu {
                    Picker("Cellular uploads", selection: $cellular) {
                        ForEach(CellularRule.allCases, id: \.self) { Text($0.name).tag($0) }
                    }
                } label: {
                    Row(title: "Cellular uploads", detail: cellular == .always ? nil : cellular == .never ? "Files wait for Wi-Fi" : "Larger files wait for Wi-Fi", value: cellular.name) { Chevron() }
                }
                .buttonStyle(.plain)
                .onChange(of: cellular) { model.relay.cellularChanged() }
                NotificationsRow(setting: SentNotices.setting, store: SentNotices.settings)
            }
            HelpCard()
        } buttons: {}
    }
}
