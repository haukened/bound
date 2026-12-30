import SwiftUI

/// Hears from iOS when uploads or downloads have finished while Bound was closed.
final class AppDelegate: NSObject, UIApplicationDelegate {
    private var isAwake = false
    private var time = UIBackgroundTaskIdentifier.invalid

    func application(_ application: UIApplication, didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
        // iOS doesn't wake Bound for this while it's still running for a moment after it was left.
        BoundApp.model.relay.broughtWhileClosed = { [weak self] in self?.wake(application) }
        SystemUploads.shared.failedWhileClosed = { [weak self] in self?.wake(application) }
        NotificationCenter.default.addObserver(forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main) { _ in
            MainActor.assumeIsolated {
                BoundApp.model.relay.opened()
                BoundApp.model.peopleRelays.opened()
            }
        }
        return true
    }

    func application(_ application: UIApplication, handleEventsForBackgroundURLSession name: String, completionHandler: @escaping () -> Void) {
        SystemUploads.shared.woken(for: name, done: completionHandler)
        wake(application)
    }

    private func wake(_ application: UIApplication) {
        let uploads = SystemUploads.shared
        guard application.applicationState == .background else { return uploads.sleep() }
        guard !isAwake else { return }
        isAwake = true
        time = application.beginBackgroundTask { [weak self] in self?.letGo(application) }
        Task {
            uploads.isWoken = true
            await uploads.hearAll()
            await BoundApp.model.wake()
            // The owner may have opened Bound meanwhile.
            if application.applicationState == .background { await BoundApp.model.moved(toBackground: true) }
            (uploads.isWoken, isAwake) = (false, false)
            uploads.sleep()
            letGo(application)
        }
    }

    private func letGo(_ application: UIApplication) {
        application.endBackgroundTask(time)
        time = .invalid
    }
}

@main
struct BoundApp: App {
    @UIApplicationDelegateAdaptor private var delegate: AppDelegate
    fileprivate static let model = AppModel()
    private var model: AppModel { Self.model }

    private static let notices = SentNotices()
    /// Kept here because adding a device or a person takes the tabs off the screen.
    @State private var tab = MainTab.home
    private var isNew: Bool { if case .new = model.stage { true } else { false } }

    init() {
        #if DEBUG
        // Tests would wait for every one of them to end.
        if ProcessInfo.processInfo.environment["BOUND_PROFILE"] != nil { UIView.setAnimationsEnabled(false) }
        #endif
        PickedFile.discardLeftovers()
        PhoneInbox.discardLeftovers()
        Self.model.files.refreshed = {
            guard case .ready = Self.model.stage else { return }
            Self.notices.update(Self.model.files.all, name: Self.model.name)
        }
    }

    var body: some Scene {
        WindowGroup {
            RootView(model: model) { MainTabs(identity: $0, tab: $tab) }
                .onChange(of: isNew) { if isNew { tab = .home } }
        }
    }
}

private enum MainTab { case home, people, history, you }

private struct MainTabs: View {
    let identity: Identity
    @Binding var tab: MainTab

    var body: some View {
        TabView(selection: $tab) {
            Tab("Home", systemImage: "house", value: MainTab.home) { DeviceNavigation { HomeView(identity: identity) } }
            Tab("People", systemImage: "person.2", value: MainTab.people) { DeviceNavigation { PeopleView(identity: identity) } }
            Tab("History", systemImage: "clock", value: MainTab.history) { DeviceNavigation { HistoryView() } }
            Tab("You", systemImage: "person", value: MainTab.you) { DeviceNavigation { YouView(identity: identity) } }
        }
    }
}

private struct HomeView: View {
    let identity: Identity
    @Environment(AppModel.self) private var model
    /// The files that "Clear" took off this screen. They stay in History.
    @AppStorage("cleared" + (profile.map { "-\($0)" } ?? "")) private var cleared = ""

    var body: some View {
        let others = identity.devices().filter { !$0.isThisDevice }
        let nearby = others.filter { model.nearby.devices.contains($0.id) }
        let waiting = model.files.all.filter(model.asksOwner)
        let recent = recent
        Screen(others.isEmpty && !model.canSend ? "No devices" : "Home") {
            ConflictCard(identity: identity)
            if !waiting.isEmpty { WaitingList(files: waiting) }
            if !others.isEmpty {
                VStack(alignment: .leading, spacing: Space.small) {
                    Text(nearby.isEmpty ? "Devices" : "Nearby").font(.title3.weight(.semibold)).accessibilityAddTraits(.isHeader)
                    DeviceList(devices: nearby.isEmpty ? others : nearby)
                }
            }
            if !recent.isEmpty {
                FileList(title: "Recent", files: recent, clear: clearing(recent))
            }
            if !model.recoveryKeySaved { RecoveryKeyCard() }
        } buttons: {
            if model.canSend { SendButton(identity: identity) } else if others.isEmpty { AddDeviceButton() }
        }
        .filesProblem(model.files)
    }

    private var recent: [TransferInfo] {
        let hidden = Set(cleared.split(separator: " ").map(String.init))
        return Array(model.files.all.filter { !model.asksOwner(about: $0) && !hidden.contains($0.key.base64EncodedString()) }.prefix(5))
    }

    /// Nothing more happens to it, or can be done about it.
    private func isDone(_ file: TransferInfo) -> Bool { file.status.isOver || file.asksOwner && !model.asksOwner(about: file) }

    /// Clears the files that are done, if any of these are.
    private func clearing(_ files: [TransferInfo]) -> (() -> Void)? {
        guard files.contains(where: isDone) else { return nil }
        return { cleared = model.files.all.filter(isDone).map { $0.key.base64EncodedString() }.joined(separator: " ") }
    }
}

private struct HistoryView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        Screen(model.files.all.isEmpty ? "No files" : "History") { FilesByDay(files: model.files.all) } buttons: {}
    }
}

private struct YouView: View {
    let identity: Identity

    var body: some View {
        Screen("You") {
            OwnNameCard(identity: identity)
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
