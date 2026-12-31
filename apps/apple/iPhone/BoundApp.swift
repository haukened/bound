import SwiftUI

private let log = Log("app")

/// Hears from iOS when uploads or downloads have finished while Bound was closed, and when the owner
/// answers a notification.
final class AppDelegate: NSObject, UIApplicationDelegate {
    private var isAwake = false
    private var time = UIBackgroundTaskIdentifier.invalid
    /// What to do once Bound is awake.
    private var work: [() async -> Void] = []
    private var notices: Notices?

    func application(_ application: UIApplication, didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
        #if DEBUG
        if NoticeTrial.transfer != nil { return true }
        #endif
        // iOS doesn't wake Bound for this while it's still running for a moment after it was left.
        BoundApp.model.relay.broughtWhileClosed = { [weak self] in self?.wake(application) }
        SystemUploads.shared.failedWhileClosed = { [weak self] in self?.wake(application) }
        NotificationCenter.default.addObserver(forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main) { _ in
            MainActor.assumeIsolated {
                BoundApp.model.relay.opened()
                BoundApp.model.peopleRelays.opened()
            }
        }
        // iOS tells right after this what the owner chose in a notification.
        let notices = Notices(model: BoundApp.model) { [weak self] work in self?.whileAwake(application, work) }
        self.notices = notices
        BoundApp.model.files.refreshed = { notices.update() }
        Task { await Notices.sayHowToReach() }
        return true
    }

    /// Notifications can be turned off in iPhone Settings meanwhile.
    func applicationWillEnterForeground(_ application: UIApplication) {
        guard notices != nil else { return }
        Task { await Notices.sayHowToReach() }
    }

    func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data) {
        BoundApp.model.relay.notify(with: token)
    }

    func application(_ application: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: any Error) {
        log.error("No push token", .error(error))
    }

    func application(_ application: UIApplication, handleEventsForBackgroundURLSession name: String, completionHandler: @escaping () -> Void) {
        SystemUploads.shared.woken(for: name, done: completionHandler)
        wake(application)
    }

    private func whileAwake(_ application: UIApplication, _ work: @escaping () async -> Void) {
        guard application.applicationState == .background else {
            Task { await work() }
            return
        }
        self.work.append(work)
        wake(application, forOwner: true)
    }

    /// What iOS wakes Bound for by itself may start later. What the owner asked for may not.
    private func wake(_ application: UIApplication, forOwner: Bool = false) {
        let uploads = SystemUploads.shared
        if forOwner { uploads.isWoken = false }
        guard application.applicationState == .background else { return uploads.sleep() }
        guard !isAwake else { return }
        isAwake = true
        time = application.beginBackgroundTask { [weak self] in self?.letGo(application) }
        Task {
            uploads.isWoken = !forOwner
            await uploads.hearAll()
            repeat {
                await BoundApp.model.wake()
                while !work.isEmpty { await work.removeFirst()() }
                // The owner may have opened Bound meanwhile.
                if application.applicationState == .background { await BoundApp.model.moved(toBackground: true) }
            } while !work.isEmpty
            await notices?.finish()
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
    static let model = AppModel()
    private var model: AppModel { Self.model }

    /// Kept here because adding a device or a person takes the tabs off the screen.
    @State private var tab = MainTab.home
    private var isNew: Bool { if case .new = model.stage { true } else { false } }
    private var root: some View {
        RootView(model: model) { MainTabs(identity: $0, tab: $tab) }
            .onChange(of: isNew) { if isNew { tab = .home } }
    }

    init() {
        #if DEBUG
        // Tests would wait for every one of them to end.
        if ProcessInfo.processInfo.environment["BOUND_PROFILE"] != nil { UIView.setAnimationsEnabled(false) }
        #endif
        PickedFile.discardLeftovers()
        PhoneInbox.discardLeftovers()
    }

    var body: some Scene {
        WindowGroup {
            #if DEBUG
            if NoticeTrial.transfer != nil { NoticeTrial() } else { root }
            #else
            root
            #endif
        }
    }
}

private enum MainTab { case home, people, history, you }

private struct MainTabs: View {
    let identity: Identity
    @Environment(AppModel.self) private var model
    @Binding var tab: MainTab

    var body: some View {
        TabView(selection: $tab) {
            Tab("Home", systemImage: "house", value: MainTab.home) { DeviceNavigation { HomeView(identity: identity) } }
            Tab("People", systemImage: "person.2", value: MainTab.people) { DeviceNavigation(showsChosen: false) { PeopleView(identity: identity) } }
            Tab("History", systemImage: "clock", value: MainTab.history) { DeviceNavigation(showsChosen: false) { HistoryView() } }
            Tab("You", systemImage: "person", value: MainTab.you) { DeviceNavigation(showsChosen: false) { YouView(identity: identity) } }
        }
        .onChange(of: model.files.toShow) { _, file in if file != nil { tab = .home } }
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
            ForgottenCard()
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
