#if os(iOS)
import Foundation

/// How large a file may be to go to or come from the relay over a cellular network without asking.
enum CellularRule: Int, CaseIterable {
    case never = 0
    case upTo50MB = 50
    case upTo200MB = 200
    case upTo1GB = 1000
    case always = -1

    static let setting = "cellular" + (profile.map { "-\($0)" } ?? "")
    private static let exceptionsKey = "cellular-exceptions" + (profile.map { "-\($0)" } ?? "")
    nonisolated(unsafe) static let settings = UserDefaults(suiteName: appGroup)
    static var usual: Self { (settings?.object(forKey: setting) as? Int).flatMap(Self.init) ?? .upTo200MB }

    var name: String {
        switch self {
        case .never: "Off"
        case .upTo50MB: "Up to 50 MB"
        case .upTo200MB: "Up to 200 MB"
        case .upTo1GB: "Up to 1 GB"
        case .always: "Any size"
        }
    }

    static func allows(_ transfer: Data, size: UInt64) -> Bool {
        let rule = usual
        switch rule {
        case .never: return false
        case .always: return true
        default: return size <= UInt64(rule.rawValue) * 1_000_000 || exceptions.contains(transfer.base64EncodedString())
        }
    }

    /// The owner chose "Send now" or "Receive now" for this file.
    static func makeException(for transfer: Data) {
        // Old ones are of no use, as those files are long over.
        settings?.set(Array((exceptions + [transfer.base64EncodedString()]).suffix(100)), forKey: exceptionsKey)
    }

    private static var exceptions: [String] { settings?.stringArray(forKey: exceptionsKey) ?? [] }
}
#endif
