import CryptoKit
import Foundation
import Observation

private let log = Log("people")

/// Brings files to other people's relays, and finds out there what became of them. The core says which to
/// ask and when, so that none of them learns when Bound is in use.
@MainActor @Observable
final class PeopleRelays {
    /// What's wrong with a relay that was tried last.
    private(set) var problems: [PersonRelay: RelayProblem] = [:]
    /// Whether this device has only a cellular network now.
    private(set) var isCellular = false

    /// When to try a relay again, and why not now.
    private struct Rest {
        let problem: RelayProblem?
        let task: Task<Void, Never>
    }

    @ObservationIgnored private let storage: any RelayStorage
    /// Something was saved, so load it again.
    @ObservationIgnored private let changed: () async -> Void
    @ObservationIgnored private let moved: (FileProgress?) -> Void
    /// The people that files can go to directly.
    @ObservationIgnored private let nearby: () -> Set<Data>
    /// The owner cancelled a file, but somebody already has it.
    @ObservationIgnored var tooLate: () -> Void = {}
    @ObservationIgnored private var identity: Identity?
    @ObservationIgnored private var signer: (any DeviceSigner)?
    @ObservationIgnored private var visits: [PersonRelay: PersonVisit] = [:]
    @ObservationIgnored private var rests: [PersonRelay: Rest] = [:]
    /// How often in a row each couldn't be reached.
    @ObservationIgnored private var failures: [PersonRelay: Int] = [:]
    @ObservationIgnored private var watch: Task<Void, Never>?
    @ObservationIgnored private var clock: Task<Void, Never>?
    /// Until then, people have a moment to be found nearby, as files go to them directly.
    @ObservationIgnored private var start = ContinuousClock.now
    /// Whether it's known which relays to ask.
    @ObservationIgnored private var hasAsked = false
    @ObservationIgnored private var lastEnded: ContinuousClock.Instant?

    var isMoving: Bool { visits.values.contains(where: \.isMoving) }
    var lastMoved: ContinuousClock.Instant? { (visits.values.map(\.lastMoved) + [lastEnded]).compactMap(\.self).max() }
    /// Whether something goes on that iOS can't finish while Bound is closed.
    var isBusy: Bool { visits.values.contains(where: \.isBusy) }
    /// Whether each relay had time to answer, or can't be reached.
    var hasSettled: Bool { identity == nil || hasAsked && visits.values.allSatisfy(\.isReady) }

    init(
        storage: any RelayStorage, changed: @escaping () async -> Void, moved: @escaping (FileProgress?) -> Void = { _ in },
        nearby: @escaping () -> Set<Data> = { [] }
    ) {
        (self.storage, self.changed, self.moved, self.nearby) = (storage, changed, moved, nearby)
    }

    /// Starts, or goes on with a newer identity or list of people.
    func use(_ identity: Identity, signer: any DeviceSigner, people: Set<Data>) {
        let isSame = self.identity?.version() == identity.version()
        if self.identity == nil { start = .now + .seconds(2) }
        (self.identity, self.signer) = (identity, signer)
        for (relay, visit) in visits where !isSame || !people.contains(relay.person) { end(visit) }
        problems = problems.filter { people.contains($0.key.person) }
        clock = clock ?? Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(3600), clock: .continuous)
                self?.updateTransfers()
            }
        }
        watch = watch ?? Task { [weak self] in
            for await isCellular in RelayCarrier.networks() {
                guard let self else { return }
                self.isCellular = isCellular
                let offline = rests.filter { $0.value.problem == .offline }.keys
                for relay in offline { rests.removeValue(forKey: relay)?.task.cancel() }
                if !offline.isEmpty { updateTransfers() }
            }
        }
        updateTransfers()
        #if os(iOS)
        Task { await takeBackStrays() }
        #endif
    }

    func stop() {
        for visit in visits.values { end(visit) }
        for rest in rests.values { rest.task.cancel() }
        watch?.cancel()
        clock?.cancel()
        (watch, clock, identity, signer, hasAsked) = (nil, nil, nil, nil, false)
        (rests, failures, problems) = ([:], [:], [:])
    }

    /// The owner sent or stopped something, or a person came near or went.
    func updateTransfers() { Task { await ask() } }

    /// Doesn't wait any longer with this person's relay, or with all of them.
    func hurry(_ person: Data? = nil) {
        if person == nil { start = .now }
        for visit in visits.values where person == nil || visit.to.person == person { visit.update(atOnce: true) }
        Task { await ask(now: person) }
    }

    /// Begins again with this person's relay, which hasn't taken a file.
    func retry(_ person: Data) {
        for visit in visits.values where visit.to.person == person { end(visit) }
        hurry(person)
    }

    /// All of them begin again, such as with other rules for cellular networks.
    func retryAll() {
        for visit in visits.values { end(visit) }
        updateTransfers()
    }

    #if os(iOS)
    /// The owner opened Bound, maybe while iOS still had it awake.
    func opened() {
        for visit in visits.values where visit.wasConnected && SystemUploads.shared.takeBackDelayed(from: visit.mark) { end(visit) }
        updateTransfers()
    }
    #endif

    private func ask(now person: Data? = nil) async {
        guard let identity, let transfers = try? await storage.transfers() else { return }
        let due: [PersonRelay]
        do {
            due = try await Task.detached { try transfers.relaysToAsk(identity: identity, now: UInt64(Date.now.timeIntervalSince1970)) }.value
        } catch {
            return log.error("Relays not listed", .error(error))
        }
        guard identity === self.identity else { return }
        hasAsked = true
        for visit in visits.values { visit.update(atOnce: visit.to.person == person) }
        for relay in due where visits[relay] == nil && (rests[relay] == nil || relay.person == person) {
            rests.removeValue(forKey: relay)?.task.cancel()
            visit(relay, identity, transfers, start: relay.person == person ? .now : start)
        }
    }

    private func visit(_ relay: PersonRelay, _ identity: Identity, _ transfers: Transfers, start: ContinuousClock.Instant) {
        guard let signer else { return }
        let visit = PersonVisit(to: relay, storage: storage, moved: moved, nearby: nearby, start: start) { [weak self] visit, news in
            self?.heard(news, from: visit)
        }
        visits[relay] = visit
        Task {
            do { try await visit.open(identity: identity, signer: signer, transfers: transfers) } catch {
                // Something changed just now, or can't be read.
                log.debug("Not asked", .person(relay.person), .error(error))
                guard visits[relay] === visit else { return }
                end(visit)
                rest(relay, nil, seconds: 3)
            }
        }
    }

    private func heard(_ news: PersonVisit.News, from visit: PersonVisit) {
        let relay = visit.to
        guard visits[relay] === visit else { return }
        switch news {
        case .connected:
            (problems[relay], failures[relay]) = (nil, nil)
            #if os(iOS)
            if SystemUploads.shared.takeBackDelayed(from: visit.mark) {
                end(visit)
                updateTransfers()
            }
            #endif
        case .peopleChanged: Task { await changed() }
        case .tooLate: tooLate()
        case .over(nil): end(visit)
        case .over(let problem?):
            end(visit)
            log.notice("Ended", .person(relay.person), .state(problem))
            let count = failures[relay, default: 0] + 1
            failures[relay] = count
            // One lost connection is normal, for example while changing networks. Just after adding each other,
            // the other side needs a moment to tell its relay.
            let isNormal = count == 1 && (problem == .offline && visit.wasConnected || problem == .refused)
            if !isNormal { problems[relay] = problem }
            let seconds: Double = switch problem {
            case .offline: min(60, 2.5 * pow(2, Double(min(count, 6))))
            case .wrongTime: 60
            // The core leaves it alone for almost as long.
            case .refused: min(600, 10 * pow(4, Double(min(count, 5) - 1))) + 2
            case .codeUsed, .damaged, .unknown, .tooOld: 600
            }
            rest(relay, problem, seconds: seconds)
        }
    }

    private func rest(_ relay: PersonRelay, _ problem: RelayProblem?, seconds: Double) {
        rests[relay]?.task.cancel()
        rests[relay] = Rest(problem: problem, task: Task { [weak self] in
            // Not all devices at the same moment.
            try? await Task.sleep(for: .seconds(seconds * .random(in: 1...1.2)))
            guard !Task.isCancelled, let self else { return }
            rests[relay] = nil
            await ask()
        })
    }

    private func end(_ visit: PersonVisit) {
        visit.end()
        visits[visit.to] = nil
        if let last = visit.lastMoved { lastEnded = max(last, lastEnded ?? last) }
    }

    #if os(iOS)
    /// Has iOS stop with files for somebody who was removed.
    private func takeBackStrays() async {
        let busy = await SystemUploads.shared.transfers().uploads.filter { $0.place != nil }
        guard !busy.isEmpty, let identity, let transfers = try? await storage.transfers(),
              let all = try? transfers.list(identity: identity, now: UInt64(Date.now.timeIntervalSince1970)) else { return }
        let known = Set(all.filter(\.isSending).map(\.id))
        for upload in busy where !known.contains(upload.transfer) { SystemUploads.shared.takeBack(upload.transfer, from: upload.place) }
    }
    #endif
}

/// One connection to a person's relay. It lasts for as long as something can become of a file there.
@MainActor
final class PersonVisit: RelayCarrier {
    enum News {
        case connected, peopleChanged, tooLate
        /// It's done, or there was a problem.
        case over(RelayProblem?)
    }

    let to: PersonRelay
    private(set) var wasConnected = false
    /// Whether files may go now.
    private(set) var isReady = false
    private let nearby: () -> Set<Data>
    private let tell: (PersonVisit, News) -> Void
    private var start: ContinuousClock.Instant
    private var waiting: Task<Void, Never>?
    private var isOver = false

    override var mark: Data? { Data(SHA256.hash(data: Data(to.relay.utf8) + to.drop).prefix(16)) }

    init(
        to: PersonRelay, storage: any RelayStorage, moved: @escaping (FileProgress?) -> Void, nearby: @escaping () -> Set<Data>,
        start: ContinuousClock.Instant, tell: @escaping (PersonVisit, News) -> Void
    ) {
        (self.to, self.nearby, self.start, self.tell) = (to, nearby, start, tell)
        super.init(storage: storage, moved: moved, log: log)
    }

    func open(identity: Identity, signer: any DeviceSigner, transfers: Transfers) async throws {
        working += 1
        defer { working -= 1 }
        let connection = try RelayConnection.toPerson(identity: identity, signer: signer, relay: to, transfers: transfers)
        #if os(iOS)
        connection.useSystemUploads(busyWith: await busyUploads())
        guard !isOver else { return connection.close() }
        #endif
        self.connection = connection
        log.debug("Connecting", .person(to.person))
        run(connection) { connection.start() }
    }

    override func end() {
        isOver = true
        waiting?.cancel()
        super.end()
    }

    /// Something changed. `atOnce` doesn't wait for the person to be found nearby.
    func update(atOnce: Bool = false) {
        if atOnce, !isReady {
            start = .now
            if wasConnected { goOn() }
        }
        guard let connection, isReady else { return }
        let nearby = Array(nearby())
        run(connection) { connection.updateTransfers(nearby: nearby) }
    }

    private func goOn() {
        waiting?.cancel()
        waiting = Task { [weak self, start] in
            if start > .now { try? await Task.sleep(until: start) }
            guard !Task.isCancelled, let self, !isReady else { return }
            isReady = true
            update()
        }
    }

    override func carryOut(_ step: RelayStep, for connection: RelayConnection) {
        switch step {
        case .connected:
            wasConnected = true
            tell(self, .connected)
            goOn()
        case .peopleChanged: tell(self, .peopleChanged)
        case .tooLate(let transfer):
            log.notice("Too late to cancel", .file(transfer))
            tell(self, .tooLate)
        case .notTaken(let transfer, let refusal):
            log.notice("Not taken", .file(transfer), .state(refusal))
            moved(nil)
        case .done: tell(self, .over(nil))
        case .ended(let problem): tell(self, .over(problem))
        default: super.carryOut(step, for: connection)
        }
    }
}
