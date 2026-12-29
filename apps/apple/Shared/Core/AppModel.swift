import Foundation
import Observation
import OSLog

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

    private let vault: Vault
    private var inBackground = false

    init() {
        let vault = Vault()
        self.vault = vault
        weak var model: AppModel?
        nearby = Nearby(storage: vault) { await model?.load() }
        model = self
    }

    var isInConflict: Bool {
        if case .ready(let identity) = stage { identity.conflict() != nil } else { false }
    }

    func load() async {
        do {
            guard let opened = try await vault.open() else { return stage = .new }
            await show(opened)
        } catch {
            log.error("Opening failed: \(error, privacy: .public)")
            stage = .failed
        }
    }

    /// iOS ends connections soon after the app leaves the screen.
    func moved(toBackground: Bool) async {
        guard toBackground != inBackground else { return }
        inBackground = toBackground
        if toBackground { nearby.stop() } else if case .ready = stage { await load() }
    }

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
            self.nearby.stop()
            try await self.vault.leave()
            self.stage = .new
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

    private func show(_ opened: Vault.Opened) async {
        recoveryKeySaved = opened.recoveryKeySaved
        guard !opened.identity.isRemoved() else {
            nearby.stop()
            return stage = .removed
        }
        stage = .ready(opened.identity)
        // With no other device ever, there's nobody to look for, and no reason to ask for Local
        // Network. A removed one still has to hear about it.
        guard opened.identity.hadOthers(), !inBackground else { return nearby.stop() }
        if let signer = try? await vault.signer(), !inBackground { nearby.use(opened.identity, signer: signer) }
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
            log.error("\(failure, privacy: .public): \(error, privacy: .public)")
            return Problem(title: failure, detail: "Restart this \(deviceKind), then try again.")
        }
    }
}

#if os(iOS)
let deviceKind = "iPhone"
#else
let deviceKind = "Mac"
#endif
