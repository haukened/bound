/// How a file that this device sends is doing, as far as notifications go.
struct SentState: Equatable {
    let status: TransferStatus
    let isSent: Bool
    private let isForPerson: Bool

    init(_ file: TransferInfo) { (status, isSent, isForPerson) = (file.status, file.isSent, file.person != nil) }

    /// What to tell the owner now that it isn't as it was before, if anything.
    func news(since before: SentState, name: String) -> String? {
        guard self != before else { return nil }
        return switch status {
        case .waiting: isSent && !before.isSent ? "Sent to \(name)" : nil
        case .delivered: "Delivered to \(name)"
        case .declined: "Declined \(isForPerson ? "by" : "on") \(name)"
        case .expired, .failed: "Not delivered to \(name)"
        case .accepted, .cancelled: nil
        }
    }

    /// Only what went wrong is worth a sound.
    var isWorthASound: Bool {
        if case .failed = status { true } else { status == .expired }
    }
}
