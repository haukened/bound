import AppKit
import UserNotifications

/// Tells the owner about files while Bound's window is closed.
@MainActor
final class Notices: NSObject {
    static let setting = "notifies"

    private let files: FilesModel
    private let open: () -> Void
    /// What each file's status was, or `nil` before the first list. What's old by then isn't news.
    private struct State: Equatable {
        let status: TransferStatus
        let asksOwner: Bool
    }
    private var known: [Data: State]?

    private enum Kind: String { case waiting, saved }
    private enum Choice: String { case save, decline, show }

    init(files: FilesModel, open: @escaping () -> Void) {
        (self.files, self.open) = (files, open)
        super.init()
        let center = UNUserNotificationCenter.current()
        center.delegate = self
        // While previews are hidden, the name stays out of sight.
        center.setNotificationCategories([
            UNNotificationCategory(
                identifier: Kind.waiting.rawValue,
                actions: [UNNotificationAction(identifier: Choice.save.rawValue, title: "Save"), UNNotificationAction(identifier: Choice.decline.rawValue, title: "Decline")],
                intentIdentifiers: [], hiddenPreviewsBodyPlaceholder: "A file"
            ),
            UNNotificationCategory(
                identifier: Kind.saved.rawValue, actions: [UNNotificationAction(identifier: Choice.show.rawValue, title: "Show in Finder")],
                intentIdentifiers: [], hiddenPreviewsBodyPlaceholder: "A file"
            ),
        ])
    }

    static func ask() async {
        _ = try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound])
    }

    /// The list of files changed. `name` says what a device is called.
    func update(name: (Data) -> String) {
        let received = files.all.filter { !$0.isSending }
        let now = Dictionary(received.map { ($0.id, State(status: $0.status, asksOwner: $0.asksOwner)) }) { first, _ in first }
        defer { known = now }
        guard let known else { return }
        for file in received where known[file.id] != now[file.id] {
            let id = file.id.base64EncodedString()
            if file.asksOwner {
                show(.waiting, id, title: "From \(name(file.device))", body: "\(file.name), \(file.kind.lowercasedUnlessShort), \(file.shownSize)")
            } else {
                UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: [id])
            }
            // If the owner chose Save, they know.
            if file.status == .delivered, known[file.id]?.status != .delivered, deviceInbox.savesAutomatically { show(.saved, id, title: "Received from \(name(file.device))", body: file.name) }
        }
    }

    private func show(_ kind: Kind, _ id: String, title: String, body: String) {
        guard FolderInbox.settings.object(forKey: Self.setting) as? Bool ?? true else { return }
        let content = UNMutableNotificationContent()
        (content.title, content.body, content.sound, content.categoryIdentifier) = (title, body, .default, kind.rawValue)
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: id, content: content, trigger: nil))
    }

    /// Does what the owner chose in a notification.
    func choose(_ choice: String, for id: String) async {
        guard let file = files.all.first(where: { !$0.isSending && $0.id.base64EncodedString() == id }) else { return open() }
        switch Choice(rawValue: choice) {
        case .save where file.asksOwner: await files.accept(file)
        case .decline where file.asksOwner: await files.decline(file)
        case .show: FolderInbox.showInFinder(file)
        default: open()
        }
    }
}

extension Notices: UNUserNotificationCenterDelegate {
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        await choose(response.actionIdentifier, for: response.notification.request.identifier)
    }

    /// Bound's own window already shows the file.
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification) async -> UNNotificationPresentationOptions {
        await NSApp.isActive ? [] : [.banner, .list, .sound]
    }
}
