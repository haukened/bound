import UIKit
import UserNotifications

/// Tells the owner how a file fared while Bound wasn't on screen.
@MainActor
final class SentNotices {
    static let setting = "notifies" + (profile.map { "-\($0)" } ?? "")
    nonisolated(unsafe) static let settings = UserDefaults(suiteName: appGroup)

    private struct State: Equatable {
        let status: TransferStatus
        let isSent: Bool
    }
    /// How each file was, or `nil` before the first list. What's old by then isn't news.
    private var known: [Data: State]?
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
        let now = Dictionary(sending.map { ($0.id, State(status: $0.status, isSent: $0.isSent)) }) { first, _ in first }
        defer { known = now }
        guard UIApplication.shared.applicationState == .background else {
            // It makes sense to ask once there's something to tell. Tests can't answer.
            if profile == nil, sending.contains(where: { !$0.status.isOver }) { Task { await NotificationsRow.ask() } }
            return
        }
        guard let known, Self.settings?.object(forKey: Self.setting) as? Bool ?? true else { return }
        for file in sending {
            guard let before = known[file.id], before != now[file.id] else { continue }
            let device = name(file.device)
            let title: String? = switch file.status {
            case .waiting: file.isSent && !before.isSent ? "Sent to \(device)" : nil
            case .delivered: "Delivered to \(device)"
            case .declined: "Declined on \(device)"
            case .expired, .failed: "Not delivered to \(device)"
            case .accepted, .cancelled: nil
            }
            guard let title else { continue }
            let content = UNMutableNotificationContent()
            (content.title, content.body, content.categoryIdentifier) = (title, file.name, Self.kind)
            // Only what went wrong is worth a sound.
            if case .failed = file.status { content.sound = .default } else if file.status == .expired { content.sound = .default }
            // A newer one takes the place of the last about the same file.
            UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: file.id.base64EncodedString(), content: content, trigger: nil))
        }
    }
}
