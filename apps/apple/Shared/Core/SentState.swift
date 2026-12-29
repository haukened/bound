/// How a file that this device sends is doing, as far as notifications go.
struct SentState: Equatable {
    let status: TransferStatus
    let isSent: Bool

    init(_ file: TransferInfo) { (status, isSent) = (file.status, file.isSent) }

    /// What to tell the owner now that it isn't as it was before, if anything.
    func news(since before: SentState, device: String) -> String? {
        guard self != before else { return nil }
        return switch status {
        case .waiting: isSent && !before.isSent ? "Sent to \(device)" : nil
        case .delivered: "Delivered to \(device)"
        case .declined: "Declined on \(device)"
        case .expired, .failed: "Not delivered to \(device)"
        case .accepted, .cancelled: nil
        }
    }

    /// Only what went wrong is worth a sound.
    var isWorthASound: Bool {
        if case .failed = status { true } else { status == .expired }
    }
}
