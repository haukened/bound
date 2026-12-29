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

    private let vault = Vault()

    func load() async {
        do {
            guard let opened = try await vault.open() else { return stage = .new }
            show(opened)
        } catch {
            log.error("Opening failed: \(error, privacy: .public)")
            stage = .failed
        }
    }

    func create(named name: String) async {
        await run("Not set up") {
            let context = try await confirmOwner("set up this \(deviceKind)")
            let (opened, words) = try await self.vault.create(named: name, confirmed: context)
            self.show(opened)
            self.words = words
        }
    }

    func showWords() async {
        await run("Not shown") {
            let context = try await confirmOwner("show your recovery key")
            self.words = try await self.vault.recoveryWords(confirmed: context)
        }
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

    private func show(_ opened: Vault.Opened) {
        recoveryKeySaved = opened.recoveryKeySaved
        stage = .ready(opened.identity)
    }

    private func run(_ failure: String, _ work: () async throws -> Void) async {
        guard !busy else { return }
        busy = true
        defer { busy = false }
        do {
            try await work()
        } catch PresenceError.notConfirmed, Keychain.Failure.notConfirmed {
            // The owner cancelled, so there's nothing to tell them.
        } catch PresenceError.noPasscode {
            problem = Problem(title: "\(failure), no passcode", detail: "Set a passcode in Settings, then try again.")
        } catch BoundError.DiskFull {
            problem = Problem(title: "\(failure), storage full", detail: nil)
        } catch {
            log.error("\(failure, privacy: .public): \(error, privacy: .public)")
            problem = Problem(title: failure, detail: "Restart this \(deviceKind), then try again.")
        }
    }
}

#if os(iOS)
let deviceKind = "iPhone"
#else
let deviceKind = "Mac"
#endif
