import Foundation
import Observation
import Synchronization
import UniformTypeIdentifiers

private let log = Log("files")

/// A file or folder the owner picked, before it's sent.
final class PickedFile: Identifiable, Sendable {
    let id = UUID()
    let url: URL
    let name: String
    let type: UTType
    let size: UInt64
    let thumbnail: Data?
    /// What was found if it's a folder.
    let folder: FolderToSend?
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

    init(url: URL, name: String, type: UTType, size: UInt64, thumbnail: Data?, folder: FolderToSend? = nil, letGo: @escaping @Sendable () -> Void) {
        (self.url, self.name, self.type, self.size, self.thumbnail, self.folder, self.letGo) = (url, name, type, size, thumbnail, folder, letGo)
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
    /// The `key` of a file whose own screen should open.
    var toShow: Data?

    /// What needs an answer from the owner.
    var waiting: [TransferInfo] { all.filter(\.asksOwner) }
    /// Whether bytes of a file go or arrive, or did a moment ago. One that broke off may go on by itself soon.
    var isMoving: Bool {
        if isPreparing || isActing || relay?.isMoving == true || peopleRelays?.isMoving == true || nearby?.isPlacing == true { return true }
        let carried = nearby?.carried ?? []
        if carried.contains(where: { id in !all.contains { $0.id == id && $0.status.isOver } }) { return true }
        let isPause = [nearby?.lastMoved, relay?.lastMoved, peopleRelays?.lastMoved].contains { $0.map { .now - $0 < Self.longestPause } ?? false }
        return isPause && all.contains { !$0.status.isOver && moved[$0.id] != nil && !bySystem.contains($0.id) }
    }
    /// Longer than it takes to connect again.
    private static let longestPause = Duration.seconds(15)
    /// Whether the relay has a file that the owner wants. iOS can get it while Bound is closed, but only
    /// once the relay was asked.
    var isWaitingForRelay: Bool { all.contains { $0.isWanted && $0.relayCopy == .something } }
    /// The owner just decided something.
    @ObservationIgnored private var isActing = false
    /// Files that iOS goes on with while Bound is closed.
    @ObservationIgnored private var bySystem: Set<Data> = []

    @ObservationIgnored private let vault: Vault
    @ObservationIgnored weak var nearby: Nearby?
    @ObservationIgnored weak var relay: RelayLink?
    @ObservationIgnored weak var peopleRelays: PeopleRelays?

    /// The list was read again.
    @ObservationIgnored var refreshed: () -> Void = {}

    /// Reads the list again when the next file expires.
    @ObservationIgnored private var expiry: Task<Void, Never>?

    init(vault: Vault) { self.vault = vault }

    func refresh() async {
        do {
            let (transfers, identity) = try await (vault.transfers(), vault.identity())
            let before = Dictionary(all.map { ($0.key, $0) }) { first, _ in first }
            all = try await Task.detached { try transfers.list(identity: identity, now: now()) }.value
            for file in all where before[file.key]?.status != file.status || before[file.key]?.relayCopy != file.relayCopy {
                log.debug(file.isSending ? "Sending" : "Receiving", .file(file.id), .device(file.device), .state(file.status), .state(file.relayCopy))
            }
            for file in all where file.status.isOver || file.isSent { moved[file.id] = nil }
            refreshed()
            waitForExpiry()
            // This also runs before the relay was asked for the first time.
            try await vault.destroySpentPrekeys(alsoFallbacks: identity.relay() == nil || relay?.hasCheckedInbox == true)
        } catch {
            log.error("Files not listed", .error(error))
        }
    }

    private func waitForExpiry() {
        expiry?.cancel()
        guard let next = all.filter({ !$0.status.isOver }).map(\.expiresAt).min() else { return }
        // The core allows for clocks that differ by 5 minutes. A file that arrives just then goes on, so
        // it isn't asked about all the time.
        let left = max(60, Double(next) - Double(now()) + 5 * 60 + 1)
        expiry = Task { [weak self] in
            // This counts while the device sleeps too.
            try? await Task.sleep(for: .seconds(left), clock: .continuous)
            if !Task.isCancelled { await self?.refresh() }
        }
    }

    func forgetAll() {
        expiry?.cancel()
        (all, moved, bySystem, toShow, problem) = ([], [:], [], nil, nil)
    }

    func note(_ progress: FileProgress) {
        moved[progress.transfer] = progress.bytes
        if progress.isBySystem { bySystem.insert(progress.transfer) } else { bySystem.remove(progress.transfer) }
    }

    /// The system still has to send or get this much of a file.
    func noteLeft(_ left: UInt64, of transfer: Data, isSending: Bool) {
        guard let file = all.first(where: { $0.id == transfer && $0.isSending == isSending }), !file.status.isOver, !file.isSent else { return }
        note(FileProgress(isBySystem: true, transfer: transfer, isSending: isSending, bytes: file.size - min(left, file.size)))
    }

    func hasWork(with other: OtherSide) -> Bool {
        all.contains { file in
            guard file.isSending else { return file.otherSide == other && file.status == .accepted }
            let isForOther = if file.isForAny, case .device = other { true } else { file.otherSide == other }
            return isForOther && file.status == .waiting
        }
    }

    /// What became of a file that should be sent.
    enum Sending {
        case sent(TransferInfo), failed
        /// None of the person's devices has left a key here yet. The original is still needed.
        case waitsForKeys
    }

    /// Encrypts a file and puts it in the outbox. Lets go of the original, unless that has to wait.
    func send(_ file: PickedFile, to receiver: Receiver, for lifetime: TimeInterval) async -> Sending {
        guard !isPreparing else { return .failed }
        isPreparing = true
        var isDone = true
        defer {
            isPreparing = false
            if isDone { file.discard() }
        }
        do {
            if let needed = missingSpace(for: file.size) {
                problem = .init(title: "Not sent, \(needed) needed", detail: nil)
                return .failed
            }
            let (transfers, identity, signer) = try await (vault.transfers(), vault.identity(), vault.signer())
            let toSend = FileToSend(
                path: file.url.path, name: file.name, mediaType: file.type.preferredMIMEType ?? "application/octet-stream",
                thumbnail: file.thumbnail, expiresAt: now() + UInt64(lifetime)
            )
            // Off the main thread, and not in the vault, which others need meanwhile.
            let sent = try await Task.detached(priority: .userInitiated) {
                switch receiver {
                case .device(let device) where file.folder != nil:
                    try reading(file.url) {
                        try transfers.sendFolder(
                            identity: identity, device: device.id, folder: file.folder!, expiresAt: toSend.expiresAt, now: now(), signer: signer,
                            progress: Patient()
                        )
                    }
                case .any where file.folder != nil:
                    try reading(file.url) {
                        try transfers.sendFolderToAny(
                            identity: identity, folder: file.folder!, expiresAt: toSend.expiresAt, now: now(), signer: signer, progress: Patient()
                        )
                    }
                case .person where file.folder != nil: throw BoundError.NotAllowed
                case .any: try transfers.sendToAny(identity: identity, file: toSend, now: now(), signer: signer, progress: Patient())
                case .device(let device):
                    try transfers.send(identity: identity, device: device.id, file: toSend, now: now(), signer: signer, progress: Patient())
                case .person(let person):
                    try transfers.sendToPerson(identity: identity, person: person.id, file: toSend, now: now(), signer: signer, progress: Patient())
                }
            }.value
            await refresh()
            update()
            return .sent(sent)
        } catch BoundError.NoPrekeys {
            switch receiver {
            case .person:
                isDone = false
                return .waitsForKeys
            case .device(let device):
                problem = .init(
                    title: "Not sent, \(device.shownName) not nearby",
                    detail: "Open Bound on \(device.shownName) near this \(deviceKind), then try again."
                )
            case .any:
                problem = .init(
                    title: "Not sent, no device nearby",
                    detail: "Open Bound on another of your devices near this \(deviceKind), then try again."
                )
            }
        } catch BoundError.NotAllowed where receiver.isPerson {
            // Something changed since they were chosen.
            problem = .init(title: "Not sent, sending to \(receiver.name) paused", detail: nil)
        } catch BoundError.Changed {
            problem = .init(title: file.folder == nil ? "Not sent, file changed" : "Not sent, folder changed", detail: nil)
        } catch {
            problem = PickFailure(error)?.problem ?? AppModel.problem("Not sent", error, log)
        }
        return .failed
    }

    func cancel(_ file: TransferInfo) async {
        await act("Not cancelled, already received") { transfers, _, _ in try transfers.cancel(id: file.id) }
    }

    func retry(_ file: TransferInfo) async {
        await act("Not sent") { transfers, _, _ in try transfers.retry(id: file.id) }
    }

    func accept(_ file: TransferInfo) async {
        await deviceInbox.prepare(for: file)
        await act("Not saved, no longer available") { transfers, _, _ in try transfers.accept(id: file.id) }
    }

    func decline(_ file: TransferInfo) async {
        await act("Not declined, no longer available") { transfers, identity, signer in
            try transfers.decline(identity: identity, signer: signer, id: file.id, now: now())
        }
    }

    /// `tooLate` says what happened if the file has moved on meanwhile.
    private func act(_ tooLate: String, _ work: @escaping @Sendable (Transfers, Identity, OwnSigner) throws -> Void) async {
        isActing = true
        defer { isActing = false }
        do {
            let (transfers, identity, signer) = try await (vault.transfers(), vault.identity(), vault.signer())
            try await Task.detached { try work(transfers, identity, signer) }.value
        } catch BoundError.Changed {
            problem = .init(title: tooLate, detail: nil)
        } catch {
            problem = AppModel.problem("Not changed", error, log)
        }
        await refresh()
        update()
    }

    private func update() {
        nearby?.updateTransfers()
        relay?.updateTransfers()
        peopleRelays?.updateTransfers()
    }
}

/// Whom a file can go to: one of the owner's devices, whichever of them the owner saves it on, or a person,
/// whichever device they use.
enum Receiver: Sendable {
    case any, device(DeviceInfo), person(PersonInfo)

    /// No device or person has this one.
    static let anyID = Data("any".utf8)

    var id: Data {
        switch self {
        case .any: Self.anyID
        case .device(let device): device.id
        case .person(let person): person.id
        }
    }
    var name: String {
        switch self {
        case .any: "Any of my devices"
        case .device(let device): device.shownName
        case .person(let person): person.name
        }
    }
    var isPerson: Bool { if case .person = self { true } else { false } }
}

/// Has the system fetch everything in a folder first, such as from iCloud, and lets nobody else save in it
/// meanwhile, if they ask.
private func reading<Result>(_ folder: URL, _ read: () throws -> Result) throws -> Result {
    var result = Swift.Result<Result, any Error> { throw BoundError.Unreadable }
    NSFileCoordinator().coordinate(readingItemAt: folder, error: nil) { _ in result = .init(catching: read) }
    return try result.get()
}

/// How much more space a file needs on this device, if there isn't enough.
private func missingSpace(for size: UInt64, besides more: UInt64 = 1 << 20) -> String? {
    guard let free = freeSpace() else { return nil }
    // A little more for the encryption itself.
    let needed = size + size / 1000 + more
    return needed > free ? Int64(clamping: needed - free).formatted(.byteCount(style: .file)) : nil
}

private func now() -> UInt64 {
    var now = UInt64(Date.now.timeIntervalSince1970)
    #if DEBUG
    // Lets a test see what happens days later.
    if let later = ProcessInfo.processInfo.environment["BOUND_TEST_LATER"].flatMap(UInt64.init) { now += later }
    #endif
    return now
}

private final class Patient: SealingProgress {
    func sealed(bytes: UInt64) -> Bool { true }
}

extension Identity {
    /// The devices that send and receive a file, unless one was removed.
    func ends(of file: TransferInfo) -> (sender: DeviceInfo, receiver: DeviceInfo)? {
        let devices = devices()
        guard let me = devices.first(where: \.isThisDevice), let other = devices.first(where: { $0.id == file.device }) else { return nil }
        return file.isSending ? (me, other) : (other, me)
    }

    /// The other devices that this one may send to.
    var receivers: [DeviceInfo] {
        let devices = devices()
        guard devices.first(where: \.isThisDevice)?.rules.sends == true else { return [] }
        return devices.filter { !$0.isThisDevice && $0.rules.receives }
    }
}

extension TransferStatus {
    var isOver: Bool { self != .waiting && self != .accepted }
}

extension TransferInfo {
    /// The owner wants it, and it isn't here yet.
    var isWanted: Bool { !isSending && status == .accepted }
    /// Tells it from one that another device happened to name the same.
    var key: Data { id + [isSending ? 1 : 0] }
    var date: Date { Date(timeIntervalSince1970: TimeInterval(createdAt)) }

    /// How its device can be reached now, or why it can't.
    enum Reach: Equatable {
        case nearby, relay, relayOffline, relayFull, away
        /// The relay is from before 0.5.
        case relayTooOld
        /// The owner keeps one of the two away from the relay.
        case onlyNearby
        /// Wi-Fi is off on this device, and nothing else would do.
        case noWiFi
        /// It's too large to go over a cellular network without asking.
        case needsWiFi
        /// The owner turned this direction off.
        case turnedOff
        /// Something about the person has to be settled first.
        case paused
        case tooLarge(limit: UInt64?)
        /// The person's relay takes nothing more for them from here.
        case gone
        /// The person's relay doesn't know this side. Their devices may not have been there yet.
        case unknown
        /// The clocks of this device and the relay differ.
        case wrongTime
        /// The device or person it came from was removed.
        case removed
    }

    /// The relay has all of it, so this device can go offline.
    var isSent: Bool { isSending && status == .waiting && relayCopy == .everything }
    /// The relay hasn't heard yet that it was cancelled.
    var isCancelling: Bool { isSending && status == .cancelled && (relayCopy == .something || relayCopy == .everything) }

    /// A few words about where it is. `name` is whoever is on the other side, and `elsewhere` the owner's
    /// device that did something with it.
    func shownStatus(with name: String, elsewhere: String?, reach: Reach) -> String {
        let isNearby = reach == .nearby
        if let text = shownElsewhere(on: elsewhere) { return text }
        return switch status {
        case .waiting where isSent: "Sent"
        case .waiting where isSending: switch reach {
            case .nearby, .relay: "Sending"
            case .relayOffline: person == nil ? "Not sent, relay offline" : "Not sent, \(name)'s relay is offline"
            case .relayFull: person == nil ? "Not sent, relay full" : "Not sent, \(name)'s relay is full"
            case .gone: "Not sent, no longer available"
            case .unknown: "Not sent, waiting for \(name)'s devices"
            case .wrongTime: "Not sent, clock is wrong"
            case .tooLarge(let limit?): "Not sent, over \(Int64(clamping: limit).formatted(.byteCount(style: .file)))"
            case .tooLarge(nil): "Not sent, too large"
            case .needsWiFi: "Waiting for Wi-Fi"
            case .relayTooOld: person == nil ? "Not sent, update your relay" : "Not sent, \(name)'s relay is too old"
            case .turnedOff where isForAny: "Not sent, sending is turned off"
            case .turnedOff: "Not sent, turned off for \(name)"
            case .paused: "Not sent, sending paused"
            case .noWiFi: "Not sent, Wi-Fi off"
            case .away where isForAny, .onlyNearby where isForAny, .removed where isForAny: "Not sent, no device nearby"
            case .away, .onlyNearby, .removed: "Not sent, \(name) not nearby"
            }
        case .waiting where reach == .removed || relayCopy == .over && !isNearby: "No longer available"
        case .waiting: "\(kind), \(shownSize)"
        case .accepted where reach == .removed || relayCopy == .over && !isNearby: "Not received, no longer available"
        case .accepted: switch reach {
            case .nearby, .relay: "Receiving"
            case .relayOffline: "Not received, relay offline"
            case .turnedOff: "Not received, turned off for \(name)"
            case .paused: "Not received, sending paused"
            case .noWiFi: "Not received, Wi-Fi off"
            case .needsWiFi: "Waiting for Wi-Fi"
            case .away, .onlyNearby, .relayFull, .relayTooOld, .tooLarge, .removed, .gone, .unknown, .wrongTime: "Not received, \(name) not nearby"
            }
        case .delivered: isSending ? "Delivered" : "Received"
        case .declined: isSending ? "Not delivered, declined" : "Declined"
        case .expired: isSending ? "Not delivered, expired" : "Not received, expired"
        case .cancelled: isCancelling ? "Cancelling" : "Cancelled"
        case .failed(.cannotOpen): isSending ? "Not delivered, can't be opened" : "Not received, can't be opened"
        case .failed(.damaged): isSending ? "Not delivered, file damaged" : "Not received, file damaged"
        case .failed(.noSpace) where isSending: "Not delivered, storage full"
        // While it's put together, one of its parts is there twice. A folder is unpacked besides.
        case .failed(.noSpace): missingSpace(for: isFolder ? size * 2 : size, besides: 65 << 20).map { "Not saved, \($0) needed" } ?? "Not saved, storage full"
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
