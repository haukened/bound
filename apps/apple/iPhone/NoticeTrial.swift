#if DEBUG
import SwiftUI
import UserNotifications

/// iOS doesn't start the process for notifications in a simulator. With `BOUND_TEST_NOTICE`, the app does
/// its work instead of its own: it takes that text as a push's transfer and shows what comes of it.
struct NoticeTrial: View {
    nonisolated static let transfer = ProcessInfo.processInfo.environment["BOUND_TEST_NOTICE"]
    private static let service = NoticeService()
    private static let shows = Shows()

    @State private var isDone = false

    var body: some View {
        Text(isDone ? "Shown" : "Asking")
            .task {
                let content = UNMutableNotificationContent()
                // None of this may be seen, except the transfer.
                (content.title, content.subtitle, content.body) = ("Foreign title", "Foreign subtitle", "Foreign text")
                (content.categoryIdentifier, content.userInfo) = ("waiting", ["t": Self.transfer ?? ""])
                let request = UNNotificationRequest(identifier: Self.transfer ?? "", content: content, trigger: nil)
                let center = UNUserNotificationCenter.current()
                center.delegate = Self.shows
                // iOS would stack those of earlier tests on top of each other.
                center.removeAllDeliveredNotifications()
                await withCheckedContinuation { done in
                    Self.service.didReceive(request) { content in
                        // Bound is closed by then, as it is when a push comes.
                        let later = UNTimeIntervalNotificationTrigger(timeInterval: 4, repeats: false)
                        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: Self.transfer ?? "", content: content, trigger: later)) { _ in done.resume() }
                    }
                }
                isDone = true
            }
    }
}

private final class Shows: NSObject, UNUserNotificationCenterDelegate {
    func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification) async -> UNNotificationPresentationOptions { [.banner, .list] }
}
#endif
