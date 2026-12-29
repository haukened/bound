import SwiftUI

@main
struct BoundApp: App {
    @NSApplicationDelegateAdaptor private var delegate: AppDelegate
    @State private var model: AppModel
    private let notices: Notices
    @AppStorage(FolderInbox.Setting.isChosen, store: FolderInbox.settings) private var hasInbox = false

    init() {
        let model = AppModel()
        _model = State(initialValue: model)
        let notices = Notices(files: model.files) { NSWorkspace.shared.open(Bundle.main.bundleURL) }
        self.notices = notices
        model.files.refreshed = { [weak notices, weak model] in
            guard case .ready(let identity) = model?.stage else { return }
            notices?.update { identity.name(of: $0) }
        }
        // Files arrive without a window too.
        Task { await model.loadOnce() }
    }

    var body: some Scene {
        Window("Bound", id: "main") {
            RootView(model: model) { identity in
                if hasInbox { DeviceNavigation { FilesView(identity: identity) } } else { InboxSetupView() }
            }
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
        guard event?.paramDescriptor(forKeyword: keyAEPropData)?.enumCodeValue == keyAELaunchedAsLogInItem else { return }
        // Nobody asked for the window.
        for window in NSApp.windows where window.canBecomeMain { window.close() }
    }

    /// Opening Bound again, or a notification, brings back its window.
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool { true }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }

    @objc private func windowsChanged(_ notification: Notification) {
        let closing = notification.name == NSWindow.willCloseNotification ? notification.object as? NSWindow : nil
        let hasWindow = NSApp.windows.contains { $0.canBecomeMain && $0.isVisible && $0 != closing }
        NSApp.setActivationPolicy(hasWindow ? .regular : .accessory)
    }
}
