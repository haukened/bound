import Foundation

/// When a new version may replace Bound. Kept apart from Sparkle, so that tests need neither it nor a network.
enum UpdateRules {
    /// What's going on in Bound that a restart would disturb.
    struct Activity {
        var hasWindow = false
        var isMoving = false
        /// Files were picked, and "Send to" isn't closed yet. They would have to be picked again.
        var isSending = false
        var isWaitingForOwner = false
        var isAddingDevice = false
    }

    @MainActor
    static func activity(of model: AppModel, _ toSend: ToSend, hasWindow: Bool) -> Activity {
        Activity(
            hasWindow: hasWindow, isMoving: model.files.isMoving || model.deletion == .running, isSending: toSend.isBusy,
            isWaitingForOwner: !model.files.waiting.isEmpty, isAddingDevice: model.pairing != nil
        )
    }

    enum Next { case install, wait, drop }

    /// What to do with a version that's ready. `isAsked` is whether the owner chose **Update**.
    static func next(isAsked: Bool, isAutomatic: Bool, _ now: Activity) -> Next {
        guard isAsked || isAutomatic else { return .drop }
        if now.isMoving || now.isSending || now.isAddingDevice { return .wait }
        return isAsked || !now.hasWindow && !now.isWaitingForOwner ? .install : .wait
    }

    /// Whether to get a version that was found, instead of only offering it. If the owner didn't let macOS
    /// install one, Bound doesn't ask for that one again by itself.
    static func gets(_ build: String, isAsked: Bool, isAutomatic: Bool, refused: String?) -> Bool {
        isAsked || isAutomatic && build != refused
    }

    /// Only test versions are offered others.
    static func channels(testVersion: Any?) -> Set<String> { testVersion as? String == "YES" ? ["beta"] : [] }

    /// Whether Bound was started by its own update. The time is short, in case that failed and the owner
    /// opens it later.
    static func isBack(from updated: Date?, now: Date = .now) -> Bool {
        updated.map { (0..<120).contains(now.timeIntervalSince($0)) } ?? false
    }
}
