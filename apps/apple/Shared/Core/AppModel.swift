import Foundation
import Observation
import OSLog
import Synchronization

/// For errors only. Never log names, words, keys or secrets.
private let log = Logger(subsystem: "us.hauken.bound", category: "app")

/// What the app shows.
@MainActor @Observable
final class AppModel {
    enum Stage {
        case loading
        case new
        case ready(Identity)
        /// Another device removed this one.
        case removed
        /// The data on this device can't be opened.
        case failed
    }

    /// Why setup or a confirmation stopped.
    struct Problem: Equatable {
        let title: String
        let detail: String?
    }

    private(set) var stage = Stage.loading
    private(set) var recoveryKeySaved = true
    /// The recovery words, only while they're on screen.
    private(set) var words: [String]?
    private(set) var busy = false
    var problem: Problem?

    /// Adding a device, while that's on screen.
    private(set) var pairing: PairingModel?

    /// The owner's other devices on this network.
    let nearby: Nearby
    /// The owner's relay, if there is one.
    let relay: RelayLink
    /// Files on their way.
    let files: FilesModel

    private let vault: Vault
    private var inBackground = false
    private var hasLoaded = false

    init(makeLink: @escaping Nearby.MakeLink = { NearbyLink(handle: $0) }) {
        let vault = Vault(inbox: deviceInbox)
        self.vault = vault
        weak var model: AppModel?
        let files = FilesModel(vault: vault)
        self.files = files
        nearby = Nearby(
            storage: vault, changed: { await model?.load() },
            moved: { progress in if let progress { files.note(progress) } else { Task { await files.refresh() } } },
            hasWork: { files.hasWork(with: $0) }, makeLink: makeLink
        )
        let nearby = nearby
        relay = RelayLink(
            storage: vault, changed: { await model?.load() },
            moved: { progress in if let progress { files.note(progress) } else { Task { await files.refresh() } } },
            nearby: { nearby.devices }
        )
        (files.nearby, files.relay) = (nearby, relay)
        nearby.devicesChanged = { model?.relay.updateTransfers() }
        model = self
    }

    var isInConflict: Bool {
        if case .ready(let identity) = stage { identity.conflict() != nil } else { false }
    }

    /// Whether a file's device can be reached now, and how.
    func reach(of file: TransferInfo) -> TransferInfo.Reach {
        if nearby.devices.contains(file.device) { return .nearby }
        // What this device receives has to be on the relay already.
        let canUseRelay = file.isSending ? file.relayCopy != .over : file.relayCopy == .something
        guard relay.address != nil, canUseRelay else { return .away }
        switch (relay.notTaken[file.id], relay.status) {
        case (.full, _): return .relayFull
        case (.tooLarge, _): return .tooLarge(limit: relay.usage?.largestFile)
        case (nil, .online), (nil, .connecting): return .relay
        case (nil, .offline): return .relayOffline
        case (nil, .refused), (nil, .wrongTime): return .away
        }
    }

    /// The first load. A view can appear more than once.
    func loadOnce() async {
        guard !hasLoaded else { return }
        hasLoaded = true
        await load()
    }

    func load() async {
        do {
            guard let opened = try await vault.open() else { return stage = .new }
            await show(opened)
        } catch {
            log.error("Opening failed: \(error.kind, privacy: .public)")
            stage = .failed
        }
    }

    /// iOS ends connections soon after the app leaves the screen.
    func moved(toBackground: Bool) async {
        guard toBackground != inBackground else { return }
        inBackground = toBackground
        if toBackground {
            #if os(iOS)
            await finishMoving()
            guard inBackground else { return }
            #endif
            disconnect()
        } else if case .ready = stage {
            await load()
        }
    }

    #if os(iOS)
    /// Lets a file that's on its way go on for as long as iOS allows, usually about 30 seconds.
    private func finishMoving() async {
        guard files.isMoving else { return }
        let time = BorrowedTime()
        // The share sheet can use this too. iOS counts the time for as long as the block runs.
        ProcessInfo.processInfo.performExpiringActivity(withReason: "Sending a file") { isOver in
            if isOver { time.end() } else { time.wait() }
        }
        while !time.isOver, inBackground, files.isMoving { try? await Task.sleep(for: .milliseconds(250)) }
        if inBackground { disconnect() }
        time.end()
    }
    #endif

    /// After being removed, goes back to the start. What's here is cleared once setup begins.
    func startOver() {
        stage = .new
    }

    func create(named name: String) async {
        await run("Not set up") {
            let context = try await confirmOwner("set up this \(deviceKind)")
            let (opened, words) = try await self.vault.create(named: name, confirmed: context)
            await self.show(opened)
            self.words = words
        }
    }

    /// Adds another device to this one's identity.
    func addDevice() {
        guard case .ready(let identity) = stage, let party = try? PairingParty.existing(identity: identity) else { return }
        startPairing(party, isNew: false)
    }

    /// Adds this device to an identity on another one.
    func join(named name: String) async {
        await run("Not added") {
            self.startPairing(try PairingParty.newDevice(keys: await self.vault.prepareToJoin(), name: name), isNew: true)
        }
    }

    /// Removes one of the owner's other devices. Returns whether it's gone.
    func remove(_ device: DeviceInfo) async -> Bool {
        var removed = false
        await run("Not removed") {
            let context = try await confirmOwner("remove \(device.shownName)")
            await self.show(try await self.vault.remove(device, confirmed: context))
            removed = true
        }
        return removed
    }

    /// Chooses which version of the device list to keep. Returns `false` if the words aren't right.
    func settle(keepingThis: Bool, words: String) async -> Bool {
        var correct = true
        await run("Not settled") {
            do {
                await self.show(try await self.vault.settle(keepingThis: keepingThis, words: words))
            } catch BoundError.WrongWords {
                correct = false
            }
        }
        return correct
    }

    /// Leaves the identity, to set this device up again.
    func leave() async {
        await run("Not changed") {
            _ = try await confirmOwner("set up this \(deviceKind) again")
            self.disconnect()
            try await self.vault.leave()
            self.files.forgetAll()
            self.stage = .new
        }
    }

    /// Asks a relay to let the owner in, and then has all the owner's devices use it. Returns whether
    /// it worked.
    func addRelay(_ code: RelayCode) async -> Bool {
        var added = false
        await run("Not added") {
            let request = try await code.registration(identity: self.vault.identity(), signer: self.vault.signer())
            let answer = try? await RelayWeb.shared.send(request)
            if let problem = answer.map({ registrationProblem(status: $0.status, body: $0.body) }) ?? .offline {
                return self.problem = Self.problem(problem)
            }
            let context = try await confirmOwner("use \(code.name())")
            await self.show(try await self.vault.useRelay(code, confirmed: context))
            added = true
        }
        return added
    }

    func removeRelay() async {
        await run("Not removed") {
            let context = try await confirmOwner("remove your relay")
            await self.show(try await self.vault.stopUsingRelay(confirmed: context))
        }
    }

    private static func problem(_ problem: RelayProblem) -> Problem {
        switch problem {
        case .offline: Problem(title: "Not added, relay offline", detail: nil)
        case .codeUsed: Problem(title: "Not added, code expired", detail: "Get a new code from the relay.")
        case .wrongTime: Problem(title: "Not added, clock is wrong", detail: "Check the date and time on this \(deviceKind).")
        case .refused, .damaged: Problem(title: "Not added, relay refused", detail: nil)
        }
    }

    func stopPairing() {
        pairing?.cancel()
        pairing = nil
    }

    private func startPairing(_ party: PairingParty, isNew: Bool) {
        pairing = PairingModel(party: party, isNew: isNew, vault: vault) { [weak self] in
            Task {
                await self?.load()
                self?.pairing = nil
            }
        }
    }

    func showWords() async {
        await run("Not shown") {
            let context = try await confirmOwner("show your recovery key")
            self.words = try await self.vault.recoveryWords(confirmed: context)
        }
    }

    /// Replaces the recovery key and shows the new words. Returns `false` if `current` isn't right.
    func replaceRecoveryKey(_ current: String) async -> Bool {
        var correct = true
        await run("Not replaced") {
            let context = try await confirmOwner("replace your recovery key")
            do {
                let (opened, words) = try await self.vault.replaceRecoveryKey(current, confirmed: context)
                await self.show(opened)
                self.words = words
            } catch BoundError.WrongWords {
                correct = false
            }
        }
        return correct
    }

    func saveWordsLater() {
        words = nil
    }

    func wordsSaved() async {
        await run("Not saved") {
            try await self.vault.forgetRecoveryWords()
            self.recoveryKeySaved = true
            self.words = nil
        }
    }

    private func disconnect() {
        nearby.stop()
        relay.stop()
    }

    private func show(_ opened: Vault.Opened) async {
        recoveryKeySaved = opened.recoveryKeySaved
        guard !opened.identity.isRemoved() else {
            disconnect()
            return stage = .removed
        }
        stage = .ready(opened.identity)
        await files.refresh()
        if let signer = try? await vault.signer(), !inBackground { relay.use(opened.identity, signer: signer) }
        // With no other device ever, there's nobody to look for, and no reason to ask for Local
        // Network. A removed one still has to hear about it.
        guard opened.identity.hadOthers(), !inBackground else { return nearby.stop() }
        if let signer = try? await vault.signer(), let transfers = try? await vault.transfers(), !inBackground {
            nearby.use(opened.identity, signer: signer, transfers: transfers)
        }
    }

    private func run(_ failure: String, _ work: () async throws -> Void) async {
        guard !busy else { return }
        busy = true
        defer { busy = false }
        do {
            try await work()
        } catch PresenceError.notConfirmed, Keychain.Failure.notConfirmed {
            // The owner cancelled, so there's nothing to tell them.
        } catch {
            problem = Self.problem(failure, error, log)
        }
    }

    /// Says what failed, and what to do about it if there's anything.
    static func problem(_ failure: String, _ error: Error, _ log: Logger) -> Problem {
        switch error {
        case PresenceError.noPasscode:
            return Problem(title: "\(failure), no passcode", detail: "Set a passcode in Settings, then try again.")
        case BoundError.DiskFull:
            return Problem(title: "\(failure), storage full", detail: nil)
        default:
            log.error("\(failure, privacy: .public): \(error.kind, privacy: .public)")
            return Problem(title: failure, detail: "Restart this \(deviceKind), then try again.")
        }
    }
}

#if os(iOS)
let deviceKind = "iPhone"
#else
let deviceKind = "Mac"
#endif

#if os(iOS)
/// Time that iOS gives the app after it left the screen.
private final class BorrowedTime: Sendable {
    private let over = Mutex(false)
    private let done = DispatchSemaphore(value: 0)
    var isOver: Bool { over.withLock { $0 } }

    func wait() { done.wait() }
    func end() {
        over.withLock { $0 = true }
        done.signal()
    }
}
#endif
