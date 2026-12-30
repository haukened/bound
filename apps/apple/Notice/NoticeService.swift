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
        notice.begin(request.content, show)
        guard let transfer = request.content.transfer else { return notice.show() }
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

    func begin(_ content: UNNotificationContent, _ show: @escaping (UNNotificationContent) -> Void) {
        let copy = content.mutableCopy() as? UNMutableNotificationContent ?? UNMutableNotificationContent()
        copy.sound = .default
        let new = Waiting(content: copy, show: show)
        waiting.withLock { $0 = new }
    }

    func tell(about file: TransferInfo, from sender: String, elsewhere: String?) {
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
