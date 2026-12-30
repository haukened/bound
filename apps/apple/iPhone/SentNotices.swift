import UIKit
import UserNotifications

/// Tells the owner how a file fared while Bound wasn't on screen.
@MainActor
final class SentNotices {
    static let setting = "notifies" + (profile.map { "-\($0)" } ?? "")
    nonisolated(unsafe) static let settings = UserDefaults(suiteName: appGroup)

    /// How each file was, or `nil` before the first list. What's old by then isn't news.
    private var known: [Data: SentState]?
    private static let kind = "sent"

    init() {
        // While previews are hidden, which is usual on the lock screen, the file's name stays out of sight.
        UNUserNotificationCenter.current().setNotificationCategories([
            UNNotificationCategory(identifier: Self.kind, actions: [], intentIdentifiers: [], hiddenPreviewsBodyPlaceholder: "A file")
        ])
    }

    /// The list of files changed. `name` says what a device is called.
    func update(_ files: [TransferInfo], name: (Data) -> String) {
        let sending = files.filter(\.isSending)
        let now = Dictionary(sending.map { ($0.id, SentState($0)) }) { first, _ in first }
        defer { known = now }
        guard UIApplication.shared.applicationState == .background else {
            // It makes sense to ask once there's something to tell. Tests can't answer.
            if profile == nil, sending.contains(where: { !$0.status.isOver }) { Task { await NotificationsRow.ask() } }
            return
        }
        guard let known, Self.settings?.object(forKey: Self.setting) as? Bool ?? true else { return }
        for file in sending {
            let state = SentState(file)
            guard let before = known[file.id], let title = state.news(since: before, device: name(file.device)) else { continue }
            let content = UNMutableNotificationContent()
            (content.title, content.body, content.categoryIdentifier) = (title, file.name, Self.kind)
            if state.isWorthASound { content.sound = .default }
            // A newer one takes the place of the last about the same file.
            UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: file.id.base64EncodedString(), content: content, trigger: nil))
        }
    }
}
