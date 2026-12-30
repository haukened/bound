import SwiftUI

struct SettingsView: View {
    @AppStorage(Lifetime.setting, store: Lifetime.settings) private var lifetime = Lifetime.week
    @AppStorage(PhoneInbox.Setting.savesAutomatically, store: PhoneInbox.settings) private var savesAutomatically = false
    @Environment(AppModel.self) private var model
    @AppStorage(CellularRule.setting, store: CellularRule.settings) private var cellular = CellularRule.upTo200MB

    var body: some View {
        Screen("Settings") {
            Card {
                SwitchRow(title: "Save automatically", detail: "Only from your own devices", isOn: $savesAutomatically)
                LifetimeRow(title: "Files expire after", lifetime: $lifetime)
                Menu {
                    Picker("Cellular use", selection: $cellular) {
                        ForEach(CellularRule.allCases, id: \.self) { Text($0.name).tag($0) }
                    }
                } label: {
                    Row(title: "Cellular use", detail: cellular == .always ? nil : cellular == .never ? "Files wait for Wi-Fi" : "Larger files wait for Wi-Fi", value: cellular.name) { Chevron() }
                }
                .buttonStyle(.plain)
                .onChange(of: cellular) { model.relay.cellularChanged() }
                NotificationsRow(setting: SentNotices.setting, store: SentNotices.settings)
            }
            ShownToPeopleCard()
            HelpCard()
        } buttons: {}
    }
}
