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
    private var knownSent: [Data: SentState]?
    private let isWindowOpen: () -> Bool
    private let post: (UNNotificationRequest) -> Void

    private enum Kind: String { case waiting, saved, sent }
    private enum Choice: String { case save, decline, show }

    init(
        files: FilesModel, open: @escaping () -> Void,
        isWindowOpen: @escaping () -> Bool = { NSApp.windows.contains { $0.canBecomeMain && $0.isVisible } },
        post: @escaping (UNNotificationRequest) -> Void = { UNUserNotificationCenter.current().add($0) }
    ) {
        (self.files, self.open, self.isWindowOpen, self.post) = (files, open, isWindowOpen, post)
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
            UNNotificationCategory(identifier: Kind.sent.rawValue, actions: [], intentIdentifiers: [], hiddenPreviewsBodyPlaceholder: "A file"),
        ])
    }

    /// The list of files changed. `name` says who's on the other side.
    func update(name: (TransferInfo) -> String) {
        updateSent(name: name)
        let received = files.all.filter { !$0.isSending }
        let now = Dictionary(received.map { ($0.id, State(status: $0.status, asksOwner: $0.asksOwner)) }) { first, _ in first }
        defer { known = now }
        guard let known else { return }
        for file in received where known[file.id] != now[file.id] {
            let id = file.id.base64EncodedString()
            if file.asksOwner {
                show(.waiting, id, title: "From \(name(file))", body: "\(file.name), \(file.kind.lowercasedUnlessShort), \(file.shownSize)")
            } else {
                UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: [id])
            }
            // If the owner chose Save, they know. They always do for a person's file.
            if file.status == .delivered, known[file.id]?.status != .delivered, deviceInbox.savesAutomatically, file.person == nil { show(.saved, id, title: "Received from \(name(file))", body: file.name) }
        }
    }

    /// How files fared that this Mac sent. The open window shows it already.
    private func updateSent(name: (TransferInfo) -> String) {
        let sending = files.all.filter(\.isSending)
        let now = Dictionary(sending.map { ($0.id, SentState($0)) }) { first, _ in first }
        defer { knownSent = now }
        guard let knownSent, !isWindowOpen() else { return }
        for file in sending {
            let state = SentState(file)
            guard let before = knownSent[file.id], let title = state.news(since: before, name: name(file)) else { continue }
            show(.sent, file.key.base64EncodedString(), title: title, body: file.name, hasSound: state.isWorthASound)
        }
    }

    private func show(_ kind: Kind, _ id: String, title: String, body: String, hasSound: Bool = true) {
        guard FolderInbox.settings.object(forKey: Self.setting) as? Bool ?? true else { return }
        let content = UNMutableNotificationContent()
        (content.title, content.body, content.sound, content.categoryIdentifier) = (title, body, hasSound ? .default : nil, kind.rawValue)
        post(UNNotificationRequest(identifier: id, content: content, trigger: nil))
    }

    /// Does what the owner chose in a notification.
    func choose(_ choice: String, for id: String) async {
        if let sent = files.all.first(where: { $0.isSending && $0.key.base64EncodedString() == id }) {
            files.toShow = sent.key
            return open()
        }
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
