import SwiftUI

struct SettingsView: View {
    @AppStorage(Lifetime.setting, store: Lifetime.settings) private var lifetime = Lifetime.week
    @AppStorage(SavesAutomatically.setting, store: SavesAutomatically.settings) private var savesAutomatically = false
    @Environment(AppModel.self) private var model
    @AppStorage(CellularRule.setting, store: CellularRule.settings) private var cellular = CellularRule.upTo200MB

    @AppStorage(Notices.setting, store: Notices.settings) private var notifies = true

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
                .onChange(of: cellular) { model.cellularChanged() }
                NotificationsRow(setting: Notices.setting, store: Notices.settings)
                    .onChange(of: notifies) { Task { await Notices.sayHowToReach() } }
            }
            ShownToPeopleCard()
            HelpCard()
            DeleteIdentityCard()
        } buttons: {}
    }
}
