import Foundation
import Observation
import OSLog
import Synchronization
import UniformTypeIdentifiers

private let log = Logger(subsystem: "us.hauken.bound", category: "files")

/// A file the owner picked, before it's sent.
final class PickedFile: Identifiable, Sendable {
    let id = UUID()
    let url: URL
    let name: String
    let type: UTType
    let size: UInt64
    let thumbnail: Data?
    /// Deletes Bound's copy, or gives up access to the original.
    let letGo: @Sendable () -> Void
    private let isOver = Mutex(false)

    /// Lets go of the file, once. Bound never keeps one that isn't encrypted.
    func discard() {
        let wasOver = isOver.withLock { isOver in
            defer { isOver = true }
            return isOver
        }
        if !wasOver { letGo() }
    }

    init(url: URL, name: String, type: UTType, size: UInt64, thumbnail: Data?, letGo: @escaping @Sendable () -> Void) {
        (self.url, self.name, self.type, self.size, self.thumbnail, self.letGo) = (url, name, type, size, thumbnail, letGo)
    }
}

/// Every file on its way to or from this device, and what the owner can do with it.
@MainActor @Observable
final class FilesModel {
    /// Newest first.
    private(set) var all: [TransferInfo] = []
    /// How many bytes of a file have gone or arrived since the app started.
    private(set) var moved: [Data: UInt64] = [:]
    /// Encrypting a file, before it can go.
    private(set) var isPreparing = false
    var problem: AppModel.Problem?

    /// What needs an answer from the owner.
    var waiting: [TransferInfo] { all.filter { !$0.isSending && $0.status == .waiting } }
    var isMoving: Bool { isPreparing || all.contains { !$0.status.isOver && moved[$0.id] != nil } }

    @ObservationIgnored private let vault: Vault
    @ObservationIgnored weak var nearby: Nearby?

    /// The list was read again.
    @ObservationIgnored var refreshed: () -> Void = {}

    init(vault: Vault) { self.vault = vault }

    func refresh() async {
        do {
            let transfers = try await vault.transfers()
            all = try await Task.detached { try transfers.list(now: now()) }.value
            for file in all where file.status.isOver { moved[file.id] = nil }
            refreshed()
            try await vault.destroySpentPrekeys()
        } catch {
            log.error("Files not listed: \(error.kind, privacy: .public)")
        }
    }

    func forgetAll() { (all, moved) = ([], [:]) }

    func note(_ progress: FileProgress) { moved[progress.transfer] = progress.bytes }

    func hasWork(with device: Data) -> Bool {
        all.contains { $0.device == device && ($0.isSending ? $0.status == .waiting : $0.status == .accepted) }
    }

    /// Encrypts a file and puts it in the outbox. Lets go of the original in any case.
    func send(_ file: PickedFile, to device: DeviceInfo, for lifetime: TimeInterval) async -> TransferInfo? {
        guard !isPreparing else { return nil }
        isPreparing = true
        defer {
            isPreparing = false
            file.discard()
        }
        do {
            if let needed = Self.missingSpace(for: file) {
                problem = .init(title: "Not sent, \(needed.formatted(.byteCount(style: .file))) needed", detail: nil)
                return nil
            }
            let (transfers, identity, signer) = try await (vault.transfers(), vault.identity(), vault.signer())
            let toSend = FileToSend(
                path: file.url.path, name: file.name, mediaType: file.type.preferredMIMEType ?? "application/octet-stream",
                thumbnail: file.thumbnail, expiresAt: now() + UInt64(lifetime)
            )
            // Off the main thread, and not in the vault, which others need meanwhile.
            let sent = try await Task.detached(priority: .userInitiated) {
                try transfers.send(identity: identity, device: device.id, file: toSend, now: now(), signer: signer, progress: Patient())
            }.value
            await refresh()
            nearby?.updateTransfers()
            return sent
        } catch BoundError.NoPrekeys {
            problem = .init(
                title: "Not sent, \(device.shownName) not nearby",
                detail: "Open Bound on \(device.shownName) near this \(deviceKind), then try again."
            )
        } catch BoundError.Changed {
            problem = .init(title: "Not sent, file changed", detail: nil)
        } catch {
            problem = AppModel.problem("Not sent", error, log)
        }
        return nil
    }

    func cancel(_ file: TransferInfo) async {
        await act("Not cancelled, already received") { transfers, _, _ in try transfers.cancel(id: file.id) }
    }

    func retry(_ file: TransferInfo) async {
        await act("Not sent") { transfers, _, _ in try transfers.retry(id: file.id) }
    }

    func accept(_ file: TransferInfo) async {
        await act("Not saved, no longer available") { transfers, _, _ in try transfers.accept(id: file.id) }
    }

    func decline(_ file: TransferInfo) async {
        await act("Not declined, no longer available") { transfers, identity, signer in
            try transfers.decline(identity: identity, signer: signer, id: file.id, now: now())
        }
    }

    /// `tooLate` says what happened if the file has moved on meanwhile.
    private func act(_ tooLate: String, _ work: @escaping @Sendable (Transfers, Identity, OwnSigner) throws -> Void) async {
        do {
            let (transfers, identity, signer) = try await (vault.transfers(), vault.identity(), vault.signer())
            try await Task.detached { try work(transfers, identity, signer) }.value
        } catch BoundError.Changed {
            problem = .init(title: tooLate, detail: nil)
        } catch {
            problem = AppModel.problem("Not changed", error, log)
        }
        await refresh()
        nearby?.updateTransfers()
    }

    /// How much more space is needed to encrypt a file, if there isn't enough.
    private static func missingSpace(for file: PickedFile) -> Int64? {
        let values = try? URL.applicationSupportDirectory.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey])
        guard let free = values?.volumeAvailableCapacityForImportantUsage, free > 0 else { return nil }
        // A little more for the encryption itself.
        let needed = Int64(file.size + file.size / 1000 + 1 << 20)
        return needed > free ? needed - free : nil
    }
}

private func now() -> UInt64 { UInt64(Date.now.timeIntervalSince1970) }

private final class Patient: SealingProgress {
    func sealed(bytes: UInt64) -> Bool { true }
}

extension TransferStatus {
    var isOver: Bool { self != .waiting && self != .accepted }
}

extension TransferInfo {
    /// Tells it from one that another device happened to name the same.
    var key: Data { id + [isSending ? 1 : 0] }
    var date: Date { Date(timeIntervalSince1970: TimeInterval(createdAt)) }
    /// "3.2 MB"
    var shownSize: String { Int64(clamping: size).formatted(.byteCount(style: .file)) }
    /// "Photo", "Video" or the kind of document
    var kind: String {
        let type = UTType(mimeType: mediaType)
        if type?.conforms(to: .image) == true { return "Photo" }
        if type?.conforms(to: .movie) == true { return "Video" }
        return URL(filePath: name).pathExtension.isEmpty ? "File" : URL(filePath: name).pathExtension.uppercased()
    }

    /// A few words about where it is. `isNearby` is whether its device can be reached now.
    func shownStatus(deviceName: String, isNearby: Bool) -> String {
        switch status {
        case .waiting where isSending: isNearby ? "Sending" : "Not sent, \(deviceName) not nearby"
        case .waiting: "\(kind), \(shownSize)"
        case .accepted: isNearby ? "Receiving" : "Not received, \(deviceName) not nearby"
        case .delivered: isSending ? "Delivered" : "Received"
        case .declined: isSending ? "Not delivered, declined" : "Declined"
        case .expired: isSending ? "Not delivered, expired" : "Not received, expired"
        case .cancelled: "Cancelled"
        case .failed(.cannotOpen): isSending ? "Not delivered, send it again" : "Not received, can't be opened"
        case .failed(.damaged): isSending ? "Not delivered, file damaged" : "Not received, file damaged"
        case .failed(.noSpace): isSending ? "Not delivered, storage full" : "Not saved, storage full"
        }
    }

    var hasFailed: Bool {
        switch status {
        case .failed, .expired: true
        case .declined: isSending
        default: false
        }
    }
}
