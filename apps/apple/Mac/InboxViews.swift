import ServiceManagement
import SwiftUI
import UserNotifications

/// The last step of setup: where files go.
struct InboxSetupView: View {
    @AppStorage(FolderInbox.Setting.isChosen, store: FolderInbox.settings) private var isChosen = false

    var body: some View {
        Screen("Inbox folder") {
            Card { FolderRow() }
            Card {
                SaveAutomaticallyRow()
                OpenAtLoginRow()
            }
        } buttons: {
            Button("Continue") {
                isChosen = true
                Task { await NotificationsRow.ask() }
            }
            .buttonStyle(.boundMain).keyboardShortcut(.defaultAction)
        }
    }
}

struct SettingsView: View {
    @AppStorage(Lifetime.setting, store: Lifetime.settings) private var lifetime = Lifetime.week
    @Environment(AppModel.self) private var model

    var body: some View {
        Screen("Settings") {
            if case .ready(let identity) = model.stage { OwnNameCard(identity: identity) }
            Card {
                FolderRow(title: "Inbox folder")
                SaveAutomaticallyRow()
                OpenAtLoginRow()
                LifetimeRow(title: "Files expire after", lifetime: $lifetime)
                NotificationsRow(setting: Notices.setting, store: FolderInbox.settings)
            }
            ShownToPeopleCard()
            UpdatesCard()
            RecoveryKeyCard()
            RelayCard()
            HelpCard()
            DeleteIdentityCard()
        } buttons: {}
    }
}

/// The inbox folder, and a button to change it.
struct FolderRow: View {
    /// Leave out to show the folder's own name.
    var title: String?
    // Only watched, to follow a change.
    @AppStorage(FolderInbox.Setting.folder, store: FolderInbox.settings) private var bookmark: Data?

    var body: some View {
        let folder = bookmark == nil ? FolderInbox.usual : deviceInbox.folder
        let name = folder?.lastPathComponent
        // Everybody knows where Downloads is.
        let parent = bookmark == nil ? nil : folder?.deletingLastPathComponent().lastPathComponent
        let detail = folder == nil ? "Folder missing" : title == nil ? parent : [parent, name].compactMap { $0 }.joined(separator: ", ")
        Row(title: title ?? name ?? "Inbox folder", detail: detail, symbol: title == nil ? "folder" : nil) {
            ChooseFolderButton(label: folder == nil ? "Choose folder" : "Change")
        }
    }
}

struct ChooseFolderButton: View {
    let label: String
    @Environment(AppModel.self) private var model
    @State private var isChoosing = false

    var body: some View {
        Button(label) { isChoosing = true }
            .buttonStyle(.boundSoft)
            .fileImporter(isPresented: $isChoosing, allowedContentTypes: [.folder]) { result in
                guard case .success(let folder) = result else { return }
                do {
                    FolderInbox.settleLeftovers()
                    try FolderInbox.use(folder)
                    // Files that couldn't be saved can be now.
                    model.nearby.updateTransfers()
                } catch {
                    model.files.problem = .init(title: "Not changed, folder can't be used", detail: nil)
                }
            }
    }
}

private struct SaveAutomaticallyRow: View {
    @AppStorage(FolderInbox.Setting.savesAutomatically, store: FolderInbox.settings) private var savesAutomatically = false

    var body: some View { SwitchRow(title: "Save automatically", detail: "Only from your own devices", isOn: $savesAutomatically) }
}

private struct OpenAtLoginRow: View {
    @State private var status = SMAppService.mainApp.status
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        SwitchRow(
            title: "Open at login", detail: status == .requiresApproval ? "Turned off in System Settings" : nil,
            isOn: Binding(get: { status == .enabled }, set: change)
        )
        // It can be changed in System Settings at any time.
        .onChange(of: scenePhase) { status = SMAppService.mainApp.status }
        .onAppear { status = SMAppService.mainApp.status }
    }

    private func change(to isOn: Bool) {
        if isOn { try? SMAppService.mainApp.register() } else { try? SMAppService.mainApp.unregister() }
        status = SMAppService.mainApp.status
        if isOn, status == .requiresApproval { SMAppService.openSystemSettingsLoginItems() }
    }
}
