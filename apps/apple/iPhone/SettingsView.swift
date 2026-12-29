import SwiftUI

struct SettingsView: View {
    @AppStorage(Lifetime.setting, store: Lifetime.settings) private var lifetime = Lifetime.week

    var body: some View {
        Screen("Settings") {
            Card { LifetimeRow(title: "Files expire after", lifetime: $lifetime) }
            HelpCard()
        } buttons: {}
    }
}
