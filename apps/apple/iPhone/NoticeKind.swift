import Foundation
import UserNotifications

/// What a notification is about. Each kind has its own buttons. The app and the process that asks the
/// relay about a push both use this.
enum NoticeKind: String, CaseIterable {
    /// A file that waits for an answer.
    case waiting
    /// A file that's saved without asking.
    case coming
    /// One that needs nothing more from the owner, here or on another device.
    case received
    case sent

    enum Choice: String { case save, decline }

    private nonisolated(unsafe) static let settings = UserDefaults(suiteName: appGroup)
    /// Part of each category's name. Only this iPhone knows it, so a push can't ask for Bound's buttons or
    /// pass for a notification that Bound made.
    private static var mark: String {
        let key = "notice-mark" + (profile.map { "-\($0)" } ?? "")
        if let mark = settings?.string(forKey: key) { return mark }
        let new = UUID().uuidString
        settings?.set(new, forKey: key)
        return new
    }
    var category: String { "\(rawValue).\(Self.mark)" }

    /// Tells iOS about them. It remembers that while Bound is closed.
    static func register() {
        let choices = [(Choice.save, "Save"), (.decline, "Decline")].map {
            UNNotificationAction(identifier: $0.rawValue, title: $1, options: .authenticationRequired)
        }
        // While previews are hidden, which is usual on the lock screen, iOS shows this instead of the name
        // and the device.
        let kinds: [(Self, [UNNotificationAction], String)] = [
            (.waiting, choices, "A file is waiting"), (.coming, [], "A file is waiting"), (.received, [], "A file"), (.sent, [], "A file"),
        ]
        UNUserNotificationCenter.current().setNotificationCategories(Set(kinds.map {
            UNNotificationCategory(identifier: $0.category, actions: $1, intentIdentifiers: [], hiddenPreviewsBodyPlaceholder: $2)
        }))
    }
}

extension UNMutableNotificationContent {
    /// Says how a file from another device or a person is doing, or what another of the owner's devices
    /// did with it. Returns `false` if there's nothing to say.
    func tell(about file: TransferInfo, from sender: String, elsewhere: String? = nil) -> Bool {
        if let elsewhere {
            (title, body, categoryIdentifier) = (elsewhere, file.name, NoticeKind.received.category)
            return true
        }
        let kind: NoticeKind
        switch file.status {
        case .waiting where file.asksOwner: kind = .waiting
        case .accepted: kind = .coming
        case .delivered: kind = .received
        default: return false
        }
        (title, body) = kind == .received ? ("Received from \(sender)", file.name) : ("From \(sender)", file.shownDetails)
        categoryIdentifier = kind.category
        return true
    }
}

extension UNNotificationContent {
    /// Which of Bound's own this is, or `nil` for a push as it came.
    var kind: NoticeKind? { NoticeKind.allCases.first { $0.category == categoryIdentifier } }

    /// The file that a push is about, or a notification of the app's own.
    var transfer: Data? {
        guard let text = userInfo["t"] as? String else { return nil }
        let base64 = text.replacing("-", with: "+").replacing("_", with: "/")
        return Data(base64Encoded: base64.padding(toLength: (base64.count + 3) / 4 * 4, withPad: "=", startingAt: 0)).flatMap { $0.count == 16 ? $0 : nil }
    }
}

extension Data {
    /// As in a push, which also gives the notification this name. Another one with the same name takes
    /// its place.
    var inPush: String { base64EncodedString().replacing("+", with: "-").replacing("/", with: "_").replacing("=", with: "") }
}
