#if os(iOS)
import Foundation

/// Which push token a relay has from this iPhone, and since when.
enum PushRecord {
    private static let key = "push" + (profile.map { "-\($0)" } ?? "")
    private nonisolated(unsafe) static let settings = UserDefaults(suiteName: appGroup)
    /// A relay forgets tokens after 90 days, and after it was restored from a backup. The protocol asks
    /// for a new one every 30 days, and Bound may not run each day.
    private static let longest: TimeInterval = 7 * 24 * 60 * 60

    /// Whether a relay may have one.
    static var isThere: Bool { settings?.object(forKey: key) != nil }

    /// Whether the relay needn't hear about it now.
    /// `takesAny` is whether the relay knows files for any of the owner's devices by now.
    static func isFresh(_ token: Data, at relay: String, takesAny: Bool) -> Bool {
        guard let saved = settings?.dictionary(forKey: key), saved["relay"] as? String == relay, saved["token"] as? Data == token,
              let date = saved["date"] as? Date, !takesAny || saved["any"] as? Bool == true else { return false }
        return abs(date.timeIntervalSinceNow) < longest
    }

    static func note(_ token: Data, at relay: String, isSaved: Bool, takesAny: Bool) {
        settings?.set(["relay": relay, "token": token, "date": isSaved ? Date.now : .distantPast, "any": takesAny], forKey: key)
    }

    /// This relay is about to be told to forget it, and may not answer.
    static func doubt(at relay: String) {
        guard var saved = settings?.dictionary(forKey: key), saved["relay"] as? String == relay else { return }
        saved["date"] = Date.distantPast
        settings?.set(saved, forKey: key)
    }

    static func forget() { settings?.removeObject(forKey: key) }

    /// Another relay may have one by now.
    static func forget(at relay: String) { if settings?.dictionary(forKey: key)?["relay"] as? String == relay { forget() } }
}
#endif
