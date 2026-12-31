import Foundation
import UniformTypeIdentifiers

// What files and devices are called. The process that shows notifications uses this too.

extension TransferInfo {
    /// "3.2 MB"
    var shownSize: String { Int64(clamping: size).formatted(.byteCount(style: .file)) }
    /// "Folder", "Photo", "Video" or the kind of document
    var kind: String {
        if isFolder { return "Folder" }
        let type = UTType(mimeType: mediaType)
        if type?.conforms(to: .image) == true { return "Photo" }
        if type?.conforms(to: .movie) == true { return "Video" }
        return URL(filePath: name).pathExtension.isEmpty ? "File" : URL(filePath: name).pathExtension.uppercased()
    }
    /// "Lease.pdf, PDF, 3.2 MB"
    var shownDetails: String { "\(name), \(kind.lowercasedUnlessShort), \(shownSize)" }
    /// It waits for the owner's answer, and can still be had.
    var asksOwner: Bool { !isSending && status == .waiting && relayCopy != .over && !isTaken && elsewhere?.state != .saving }
    /// What another of the owner's devices does or did with a file that both could take. `device` is what that one is called.
    func shownElsewhere(on device: String?) -> String? {
        let place = device ?? "another device"
        return switch (status, elsewhere?.state) {
        case (.cancelled, .saved): "Saved on \(place)"
        case (.cancelled, .declined): "Declined on \(place)"
        case (.waiting, let state) where !isSending && (isTaken || state == .saving): "Saving on \(place)"
        // The owner chose to save it here a moment later.
        case (.accepted, let state) where isTaken || state == .saving: "Being saved on \(place)"
        default: nil
        }
    }
}

extension String {
    /// "photo", but still "PDF"
    var lowercasedUnlessShort: String { self == uppercased() ? self : lowercased() }
}

extension DeviceInfo {
    var shownName: String { name ?? "Unknown device" }
}

extension Identity {
    /// What a device is called, even one that isn't there any more.
    func name(of device: Data) -> String {
        devices().first { $0.id == device }?.shownName ?? "Removed device"
    }
}

/// How long a file may take to arrive.
enum Lifetime: Int, CaseIterable {
    case hour = 3600
    case day = 86400
    case week = 604_800
    case month = 2_592_000

    var name: String {
        switch self {
        case .hour: "1 hour"
        case .day: "1 day"
        case .week: "7 days"
        case .month: "30 days"
        }
    }

    /// Where the owner's usual choice is kept. The share sheet uses it too.
    static let setting = "lifetime" + (profile.map { "-\($0)" } ?? "")
    #if os(iOS)
    nonisolated(unsafe) static let settings = UserDefaults(suiteName: appGroup)
    #else
    nonisolated(unsafe) static let settings: UserDefaults? = FolderInbox.settings
    #endif
    static var usual: Self { (settings?.object(forKey: setting) as? Int).flatMap(Self.init) ?? .week }
}
