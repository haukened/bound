import SwiftUI

@main
struct BoundApp: App {
    @NSApplicationDelegateAdaptor private var delegate: AppDelegate
    @State private var model: AppModel
    fileprivate static var toSend: ToSend?
    private let toSend: ToSend
    private let notices: Notices
    private let updates: Updates
    @AppStorage(FolderInbox.Setting.isChosen, store: FolderInbox.settings) private var hasInbox = false

    init() {
        let model = AppModel()
        _model = State(initialValue: model)
        let showWindow = { _ = NSWorkspace.shared.open(Bundle.main.bundleURL) }
        toSend = ToSend(model: model, showWindow: showWindow)
        Self.toSend = toSend
        let notices = Notices(files: model.files, open: showWindow)
        self.notices = notices
        PickedFile.discardLeftovers()
        model.files.refreshed = { [weak notices, weak model] in
            guard case .ready(let identity) = model?.stage else { return }
            notices?.update { identity.name(of: $0) }
        }
        let start = Date.now
        updates = Updates { [weak model] in
            UpdateRules.Activity(
                // Right after Bound was opened, its window is still on the way.
                hasWindow: NSApp.hasWindow() || start.timeIntervalSinceNow > -10, isMoving: model?.files.isMoving == true,
                isWaitingForOwner: model?.files.waiting.isEmpty == false, isAddingDevice: model?.pairing != nil
            )
        }
        // Files arrive without a window too.
        Task { await model.loadOnce() }
    }

    var body: some Scene {
        Window("Bound", id: "main") {
            RootView(model: model) { identity in
                if hasInbox {
                    SendArea(identity: identity) { DeviceNavigation { FilesView(identity: identity) } }
                } else {
                    InboxSetupView()
                }
            }
            .environment(updates)
            .environment(toSend)
            .frame(minWidth: 480, minHeight: 480)
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 640, height: 560)

        MenuBarExtra {
            MenuView(model: model)
        } label: {
            Image(.menuBar).accessibilityLabel(model.files.waiting.isEmpty ? "Bound" : "Bound, a file is waiting")
        }
        .menuBarExtraStyle(.window)
    }
}

/// Keeps Bound in the menu bar while its window is closed.
@MainActor
private final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        NotificationCenter.default.addObserver(self, selector: #selector(windowsChanged), name: NSWindow.didBecomeMainNotification, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(windowsChanged), name: NSWindow.willCloseNotification, object: nil)
        let event = NSAppleEventManager.shared().currentAppleEvent
        let isLogin = event?.paramDescriptor(forKeyword: keyAEPropData)?.enumCodeValue == keyAELaunchedAsLogInItem
        guard Updates.isBack() || isLogin else { return }
        // Nobody asked for the window.
        for window in NSApp.windows where window.canBecomeMain { window.close() }
    }

    /// Opening Bound again, or a notification, brings back its window.
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool { true }

    /// Files dropped on the Dock icon, or from the Share menu.
    func application(_ application: NSApplication, open urls: [URL]) {
        Task { await BoundApp.toSend?.add(urls) }
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }

    @objc private func windowsChanged(_ notification: Notification) {
        let closing = notification.name == NSWindow.willCloseNotification ? notification.object as? NSWindow : nil
        NSApp.setActivationPolicy(NSApp.hasWindow(besides: closing) ? .regular : .accessory)
    }
}

private extension NSApplication {
    /// A minimized window is in the Dock, so it counts too.
    func hasWindow(besides closing: NSWindow? = nil) -> Bool {
        windows.contains { $0.canBecomeMain && ($0.isVisible || $0.isMiniaturized) && $0 != closing }
    }
}
