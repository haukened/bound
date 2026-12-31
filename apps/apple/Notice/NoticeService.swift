import Foundation
import Synchronization
import UserNotifications

private let log = Log("notice")

/// Turns "A file is waiting" into what the file is and who sent it. iOS runs this for up to 30 seconds
/// when a push comes, also while the iPhone is locked, and shows nothing until it's done.
@objc(NoticeService)
final class NoticeService: UNNotificationServiceExtension {
    private let notice = Notice()

    override func didReceive(_ request: UNNotificationRequest, withContentHandler show: @escaping (UNNotificationContent) -> Void) {
        let transfer = request.content.transfer
        notice.begin(about: transfer, show)
        guard let transfer else { return notice.show() }
        Task { [notice] in
            await PushedFile(transfer: transfer).ask { notice.tell(about: $0, from: $1, elsewhere: $2) }
            notice.show()
        }
    }

    override func serviceExtensionTimeWillExpire() {
        log.notice("Out of time")
        notice.show()
    }
}

/// The notification with what's known so far. It's shown once, whoever is first.
private final class Notice: Sendable {
    private struct Waiting: @unchecked Sendable {
        let content: UNMutableNotificationContent
        let show: (UNNotificationContent) -> Void
    }
    private let waiting = Mutex<Waiting?>(nil)

    /// Nothing but the transfer's ID comes from the push, as the relay can write anything in it.
    func begin(about transfer: Data?, _ show: @escaping (UNNotificationContent) -> Void) {
        let content = UNMutableNotificationContent()
        (content.body, content.sound) = ("A file is waiting", .default)
        if let transfer { content.userInfo = ["t": transfer.inPush] }
        let new = Waiting(content: content, show: show)
        waiting.withLock { $0 = new }
    }

    func tell(about file: TransferInfo, from sender: String, elsewhere: String?) {
        // After an update, the app may not have done so yet.
        NoticeKind.register()
        waiting.withLock { _ = $0?.content.tell(about: file, from: sender, elsewhere: elsewhere) }
    }

    func show() {
        let last = waiting.withLock { waiting in
            defer { waiting = nil }
            return waiting
        }
        last.map { $0.show($0.content) }
    }
}
