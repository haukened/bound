import UIKit
import UserNotifications

private let log = Log("notices")

/// Tells the owner about files while Bound isn't on screen. A push about a file that waits is handled by
/// a process of its own, but what the owner then answers comes here.
@MainActor
final class Notices: NSObject {
    static let setting = "notifies" + (profile.map { "-\($0)" } ?? "")
    nonisolated(unsafe) static let settings = UserDefaults(suiteName: appGroup)
    private static var areWanted: Bool { settings?.object(forKey: setting) as? Bool ?? true }

    private let model: AppModel
    /// Runs something with Bound awake and in touch with the relay.
    private let whileAwake: (@escaping () async -> Void) -> Void
    private struct State: Equatable {
        let sent: SentState
        let asksOwner: Bool
        /// What another of the owner's devices did with it.
        let elsewhere: String?
    }
    /// How each file was, or `nil` before the first list. What's old by then isn't news.
    private var known: [Data: State]?
    /// The `key` of a file that should open once it's in the list, and until when.
    private var toOpen: (file: Data, until: Date)?
    /// What was posted or removed last. One after the other, or an old one could take away a new one.
    private var last: Task<Void, Never>?

    init(model: AppModel, whileAwake: @escaping (@escaping () async -> Void) -> Void) {
        (self.model, self.whileAwake) = (model, whileAwake)
        super.init()
        NoticeKind.register()
        UNUserNotificationCenter.current().delegate = self
    }

    // MARK: Telling

    /// The list of files changed.
    func update() {
        guard case .ready = model.stage else { return }
        let files = model.files.all
        let now = Dictionary(files.map { ($0.key, State(sent: SentState($0), asksOwner: model.asksOwner(about: $0), elsewhere: model.statusElsewhere(of: $0))) }) { first, _ in first }
        defer { known = now }
        open()
        tidy()
        guard UIApplication.shared.applicationState == .background else {
            // It makes sense to ask once there's something to tell. Tests can't answer.
            if profile == nil, files.contains(where: { !$0.status.isOver }) {
                Task {
                    await NotificationsRow.ask()
                    await Self.sayHowToReach()
                }
            }
            return
        }
        guard let known else { return }
        for file in files where known[file.key] != now[file.key] {
            let (before, state) = (known[file.key], now[file.key])
            if file.isSending {
                guard let before, let title = SentState(file).news(since: before.sent, name: model.nameInNotice(of: file)) else { continue }
                let content = UNMutableNotificationContent()
                (content.title, content.body, content.categoryIdentifier) = (title, file.name, NoticeKind.sent.category)
                if SentState(file).isWorthASound { content.sound = .default }
                // A newer one takes the place of the last about the same file.
                post(content, as: file.id.base64EncodedString())
            } else if let elsewhere = state?.elsewhere, before?.sent.status == .accepted, before?.elsewhere != elsewhere {
                // The owner chose to save it here, but another device was faster.
                let content = UNMutableNotificationContent()
                if content.tell(about: file, from: model.name(of: file), elsewhere: elsewhere) { post(content, about: file.id) }
            } else if state?.asksOwner == true && before?.asksOwner != true || file.status == .delivered && before?.sent.status != .delivered {
                // The relay sends no push about a file that Bound heard of itself.
                let content = UNMutableNotificationContent()
                guard content.tell(about: file, from: model.name(of: file)) else { continue }
                if file.status == .waiting { content.sound = .default }
                post(content, about: file.id)
            }
        }
    }

    /// Takes the place of the push about the same file.
    private func post(_ content: UNMutableNotificationContent, about transfer: Data) {
        content.userInfo = ["t": transfer.inPush]
        post(content, as: transfer.inPush)
    }

    private func post(_ content: UNMutableNotificationContent, as name: String) {
        guard Self.areWanted else { return }
        let request = UNNotificationRequest(identifier: name, content: content, trigger: nil)
        inTurn {
            do { try await UNUserNotificationCenter.current().add(request) } catch { log.debug("Not shown", .error(error)) }
        }
    }

    /// Takes away questions that were answered or are out of date.
    private func tidy() {
        let files = Dictionary(model.files.all.filter { !$0.isSending }.map { ($0.id, $0) }) { first, _ in first }
        inTurn {
            let center = UNUserNotificationCenter.current()
            let old = await center.deliveredNotifications().map(\.request).filter { request in
                guard let transfer = request.content.transfer, let file = files[transfer],
                      ![.received, .sent].contains(request.content.kind) else { return false }
                return file.status == .accepted ? request.content.kind == .waiting : !file.asksOwner
            }
            if !old.isEmpty { center.removeDeliveredNotifications(withIdentifiers: old.map(\.identifier)) }
        }
    }

    private func inTurn(_ work: @escaping @MainActor () async -> Void) {
        last = Task { [last] in
            await last?.value
            await work()
        }
    }

    /// Waits until everything was posted.
    func finish() async { await last?.value }

    // MARK: Answers

    private func open() {
        guard let (file, until) = toOpen else { return }
        if until > .now, !model.files.all.contains(where: { $0.key == file }) { return }
        toOpen = nil
        if until > .now { model.files.toShow = file }
    }

    /// Does what the owner chose in a notification. `kind` is `nil` for one that Bound didn't make.
    private func choose(_ choice: String, in kind: NoticeKind?, about transfer: Data?, named name: String, _ body: String) async {
        guard let transfer else {
            // One that this iPhone sent.
            guard kind == .sent, let sent = Data(base64Encoded: name) else { return }
            toOpen = (sent + [1], .now + 60)
            return open()
        }
        let received = transfer + [0]
        guard let choice = NoticeKind.Choice(rawValue: choice) else {
            toOpen = (received, .now + 60)
            return open()
        }
        await withCheckedContinuation { done in
            whileAwake { [self] in
                if kind == .waiting { await answer(choice, transfer, body) } else { askAgain(about: transfer) }
                done.resume()
            }
        }
    }

    /// The owner answered a question that isn't Bound's, such as one from before an update. It may have named
    /// another file, so the answer doesn't count.
    private func askAgain(about transfer: Data) {
        guard let file = model.files.all.first(where: { !$0.isSending && $0.id == transfer }), model.asksOwner(about: file) else { return }
        let content = UNMutableNotificationContent()
        guard content.tell(about: file, from: model.name(of: file)) else { return }
        content.sound = .default
        post(content, about: transfer)
    }

    private func answer(_ choice: NoticeKind.Choice, _ transfer: Data, _ body: String) async {
        let find = { [model] in model.files.all.first { !$0.isSending && $0.id == transfer } }
        let tell = { [self] (title: String) in
            let content = UNMutableNotificationContent()
            (content.title, content.body, content.categoryIdentifier, content.sound) = (title, body, NoticeKind.received.category, .default)
            post(content, about: transfer)
        }
        let file = find()
        guard let file, model.asksOwner(about: file) else {
            if let elsewhere = file.flatMap(model.statusElsewhere) {
                // Then there's nothing left to decline.
                return choice == .save ? tell(elsewhere) : ()
            }
            // It may have come another way, or been answered in Bound.
            let isFine = file.map { $0.status == .accepted || $0.status == .delivered || $0.status == .declined } ?? false
            if choice == .save, !isFine { tell("No longer available") }
            return
        }
        if choice == .decline { return await model.files.decline(file) }
        await model.files.accept(file)
        if let problem = model.files.problem, UIApplication.shared.applicationState == .background {
            tell(problem.title)
            return model.files.problem = nil
        }
        guard let file = find(), file.status == .accepted else { return }
        // It comes the next time that Bound is open.
        if ![.nearby, .relay].contains(model.reach(of: file)) { tell(model.status(of: file)) }
    }

    // MARK: Push

    /// Has the relay reach this iPhone through Apple as long as the owner wants notifications. Call it
    /// whenever that may have changed. Apple can also change what the relay needs at each launch.
    static func sayHowToReach() async {
        let status = await UNUserNotificationCenter.current().notificationSettings().authorizationStatus
        guard areWanted, status != .denied else { return BoundApp.model.relay.notify(with: nil) }
        #if DEBUG
        // Apple has other tokens for these builds, which no relay can use.
        if let test = testSettings["BOUND_TEST_PUSH"] { BoundApp.model.relay.notify(with: Data(test.utf8)) }
        #else
        UIApplication.shared.registerForRemoteNotifications()
        #endif
    }
}

extension Notices: UNUserNotificationCenterDelegate {
    /// Not the async version: UIKit wants to hear that it's done on the main thread, and stops Bound otherwise.
    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse, withCompletionHandler done: @escaping () -> Void
    ) {
        let (choice, request) = (response.actionIdentifier, response.notification.request)
        let (kind, transfer, name, body) = (request.content.kind, request.content.transfer, request.identifier, request.content.body)
        nonisolated(unsafe) let done = done
        Task { @MainActor in
            await choose(choice, in: kind, about: transfer, named: name, body)
            done()
        }
    }

    /// Bound itself already shows the file.
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification) async -> UNNotificationPresentationOptions { [] }
}
