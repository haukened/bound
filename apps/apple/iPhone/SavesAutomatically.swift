import Foundation

/// Whether files from the owner's other devices are saved without asking. Notifications need to know too.
enum SavesAutomatically {
    static let setting = "savesAutomatically" + (profile.map { "-\($0)" } ?? "")
    nonisolated(unsafe) static let settings = UserDefaults(suiteName: appGroup)
    static var isOn: Bool { settings?.bool(forKey: setting) ?? false }
}
