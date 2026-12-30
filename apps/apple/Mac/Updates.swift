import AppKit
import Observation
import Sparkle

private let log = Log("updates")

/// Keeps Bound up to date. Sparkle finds, checks and installs new versions, and this decides when, and says
/// what's going on in Bound's own settings instead of Sparkle's windows.
@MainActor @Observable
final class Updates: NSObject {
    enum State: Equatable {
        case idle, checking, upToDate
        case failed(String)
        case available(String)
        /// How much has arrived, once that's known.
        case getting(String, Double?)
        case ready(String)
    }

    private(set) var state = State.idle
    private(set) var isAutomatic = true
    /// The owner chose **Update**, so a window or a waiting file is no reason to wait.
    private(set) var isAsked = false
    /// Whether **Check for updates** can work. Debug builds never ask anyone.
    var canCheck: Bool { updater != nil }

    @ObservationIgnored private let activity: () -> UpdateRules.Activity
    @ObservationIgnored private var updater: SPUUpdater?
    @ObservationIgnored private var found: (name: String, build: String)?
    @ObservationIgnored private var size: (arrived: UInt64, all: UInt64) = (0, 0)
    @ObservationIgnored private var stopDownload: (() -> Void)?
    /// Answers Sparkle, which waits with a version that's ready.
    @ObservationIgnored private var finish: ((SPUUserUpdateChoice) -> Void)?
    @ObservationIgnored private var waiting: Task<Void, Never>?

    private enum Setting {
        static let refused = "refusedUpdate"
        static let updated = "updatedAt"
    }

    init(activity: @escaping () -> UpdateRules.Activity) {
        self.activity = activity
        super.init()
        #if !DEBUG
        let updater = SPUUpdater(hostBundle: .main, applicationBundle: .main, userDriver: self, delegate: self)
        do {
            try updater.start()
            (self.updater, isAutomatic) = (updater, updater.automaticallyChecksForUpdates)
        } catch {
            log.error("Not started", .error(error))
        }
        #endif
    }

    /// Whether Bound was started by its own update, so that nobody asked for its window. Only true once.
    static func isBack() -> Bool {
        defer { UserDefaults.standard.removeObject(forKey: Setting.updated) }
        return UpdateRules.isBack(from: UserDefaults.standard.object(forKey: Setting.updated) as? Date)
    }

    func setAutomatic(_ isOn: Bool) {
        isAutomatic = isOn
        updater?.automaticallyChecksForUpdates = isOn
        guard !isOn, !isAsked else { return }
        stopDownload?()
        settle()
    }

    func check() { begin(.checking) { $0.checkForUpdates() } }

    /// Installs a version that was offered, without waiting for the window to close.
    func install() {
        if finish != nil {
            isAsked = true
            return settle()
        }
        guard case .available(let name) = state else { return }
        begin(.getting(name, nil)) {
            self.isAsked = true
            $0.checkForUpdates()
        }
    }

    /// At launch, and during a check by itself, Sparkle is busy and would ignore the owner.
    private func begin(_ new: State, _ work: @escaping (SPUUpdater) -> Void) {
        guard let updater else { return }
        state = new
        Task {
            while updater.sessionInProgress {
                try? await Task.sleep(for: .milliseconds(100))
                // That check answered.
                guard state == new else { return }
            }
            work(updater)
        }
    }

    // MARK: What Sparkle tells

    func found(_ name: String, build: String, isReady: Bool = false, answer: @escaping (SPUUserUpdateChoice) -> Void) {
        found = (name, build)
        if isReady { return hold(answer) }
        let refused = UserDefaults.standard.string(forKey: Setting.refused)
        let gets = UpdateRules.gets(build, isAsked: isAsked, isAutomatic: isAutomatic, refused: refused)
        state = gets ? .getting(name, nil) : .available(name)
        answer(gets ? .install : .dismiss)
    }

    func hold(_ answer: @escaping (SPUUserUpdateChoice) -> Void) {
        (finish, stopDownload) = (answer, nil)
        state = .ready(found?.name ?? "")
        waiting?.cancel()
        waiting = Task { [weak self] in
            while !Task.isCancelled, self?.finish != nil {
                self?.settle()
                try? await Task.sleep(for: .seconds(5))
            }
        }
    }

    private func settle() {
        guard let finish else { return }
        switch UpdateRules.next(isAsked: isAsked, isAutomatic: isAutomatic, activity()) {
        case .wait: return
        case .install:
            log.notice("Installing")
            finish(.install)
        case .drop:
            state = .idle
            finish(.skip)
        }
        self.finish = nil
    }

    func failed(_ error: any Error) {
        log.error("Failed", .error(error))
        let hadFound = switch state { case .getting, .ready: true; default: false }
        let causes = Array(sequence(first: error as NSError) { $0.userInfo[NSUnderlyingErrorKey] as? NSError })
        func isAny(_ codes: SUError...) -> Bool { causes.contains { $0.domain == SUSparkleErrorDomain && codes.map { Int($0.rawValue) }.contains($0.code) } }
        let reason = if isAny(.runningTranslocated, .runningFromDiskImageError) {
            "move Bound to Applications"
        } else if causes.contains(where: { $0.domain == NSURLErrorDomain && $0.code == NSURLErrorNotConnectedToInternet }) {
            "offline"
        } else if isAny(.signatureError, .validationError) {
            "file damaged"
        } else {
            "try again later"
        }
        state = .failed("Not \(hadFound ? "updated" : "checked"), \(reason)")
    }

    /// Whatever was going on is over. What it led to stays.
    func ended() {
        (finish, stopDownload) = (nil, nil)
        switch state {
        case .checking, .getting, .ready: state = .idle
        case .idle, .upToDate, .failed, .available: break
        }
    }

    /// macOS asked the owner, who said no.
    func refused() {
        guard let found else { return }
        UserDefaults.standard.set(found.build, forKey: Setting.refused)
        state = .available(found.name)
    }
}

extension Updates: SPUUserDriver {
    // Never called, because Info.plist answers it.
    func show(_ request: SPUUpdatePermissionRequest, reply: @escaping (SUUpdatePermissionResponse) -> Void) {
        reply(SUUpdatePermissionResponse(automaticUpdateChecks: isAutomatic, sendSystemProfile: false))
    }

    func showUserInitiatedUpdateCheck(cancellation: @escaping () -> Void) {}

    func showUpdateFound(with item: SUAppcastItem, state: SPUUserUpdateState, reply: @escaping (SPUUserUpdateChoice) -> Void) {
        // All test versions of 0.2.0 are called that.
        let name = item.channel == nil ? item.displayVersionString : "\(item.displayVersionString) (\(item.versionString))"
        found(name, build: item.versionString, isReady: state.stage == .installing, answer: reply)
    }

    func showUpdateReleaseNotes(with downloadData: SPUDownloadData) {}
    func showUpdateReleaseNotesFailedToDownloadWithError(_ error: any Error) {}

    func showUpdateNotFoundWithError(_ error: any Error, acknowledgement: @escaping () -> Void) {
        let reason = ((error as NSError).userInfo[SPUNoUpdateFoundReasonKey] as? NSNumber)?.int32Value
        state = reason == SPUNoUpdateFoundReason.systemIsTooOld.rawValue ? .failed("Not updated, macOS too old") : .upToDate
        acknowledgement()
    }

    func showUpdaterError(_ error: any Error, acknowledgement: @escaping () -> Void) {
        failed(error)
        acknowledgement()
    }

    func showDownloadInitiated(cancellation: @escaping () -> Void) { (stopDownload, size) = (cancellation, (0, 0)) }
    func showDownloadDidReceiveExpectedContentLength(_ expectedContentLength: UInt64) { size.all = expectedContentLength }

    func showDownloadDidReceiveData(ofLength length: UInt64) {
        size.arrived += length
        guard case .getting(let name, _) = state, size.all > 0 else { return }
        state = .getting(name, min(1, Double(size.arrived) / Double(size.all)))
    }

    func showDownloadDidStartExtractingUpdate() { stopDownload = nil }
    func showExtractionReceivedProgress(_ progress: Double) {}
    func showReady(toInstallAndRelaunch reply: @escaping (SPUUserUpdateChoice) -> Void) { hold(reply) }
    func showInstallingUpdate(withApplicationTerminated applicationTerminated: Bool, retryTerminatingApplication: @escaping () -> Void) {}
    func showUpdateInstalledAndRelaunched(_ relaunched: Bool, acknowledgement: @escaping () -> Void) { acknowledgement() }
    func dismissUpdateInstallation() { ended() }
}

extension Updates: SPUUpdaterDelegate {
    func allowedChannels(for updater: SPUUpdater) -> Set<String> {
        UpdateRules.channels(testVersion: Bundle.main.object(forInfoDictionaryKey: "BoundIsTestVersion"))
    }

    /// Sparkle needs a moment to stop its clock after the switch is turned off.
    func updater(_ updater: SPUUpdater, mayPerform updateCheck: SPUUpdateCheck) throws {
        if updateCheck == .updatesInBackground, !isAutomatic { throw CancellationError() }
    }

    func updaterWillRelaunchApplication(_ updater: SPUUpdater) { UserDefaults.standard.set(Date.now, forKey: Setting.updated) }

    func updater(_ updater: SPUUpdater, didAbortWithError error: any Error) {
        if (error as NSError).code == Int(SUError.installationCanceledError.rawValue) { refused() }
    }

    func updater(_ updater: SPUUpdater, didFinishUpdateCycleFor updateCheck: SPUUpdateCheck, error: (any Error)?) { isAsked = false }
}
