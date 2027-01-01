import Foundation
import LocalAuthentication
import Observation
#if os(macOS)
import ServiceManagement
#endif
import Synchronization
import UserNotifications

/// For errors only. Never log names, words, keys or secrets.
private let log = Log("app")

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

    /// Adding a device or a person, while that's on screen.
    private(set) var pairing: PairingModel?
    /// The people the owner added, and what they call the owner.
    private(set) var people: People?
    /// How often it was read. Something about them may have changed that it doesn't show, such as their keys.
    private(set) var peopleReads = 0
    /// Asks what people should call the owner, before the first one is added.
    private(set) var asksOwnName = false
    /// Somebody who was just added.
    private(set) var addedPerson: AddedPerson?
    /// Which changes to each person's devices the owner has seen.
    private var seenChanges = SeenChanges.saved { didSet { if seenChanges != oldValue { SeenChanges.saved = seenChanges } } }
    /// The last step of setting up, after the owner's second device was added.
    private(set) var offersRelay = false
    /// This device just got the owner's identity back.
    private(set) var hasRecovered = false
    /// Deleting the owner's identity, from their yes until nothing is left here.
    enum Deletion: Equatable {
        case running
        /// These relays may still have it. There are none if it broke off, such as when Bound was closed.
        case stopped([Vault.RelayLeft])
    }
    private(set) var deletion: Deletion?

    /// The owner's other devices on this network.
    let nearby: Nearby
    /// The owner's relay, if there is one.
    let relay: RelayLink
    /// The relays of the people that files go to.
    let peopleRelays: PeopleRelays
    /// Files on their way.
    let files: FilesModel

    let vault: Vault
    private var inBackground = false
    /// iOS woke Bound for a transfer, and it isn't on screen.
    private var isWoken = false
    /// A device that was added while there were others, one of which it may have replaced.
    private(set) var justAdded: DeviceInfo?
    private var hasLoaded = false
    private let makePairingLink: PairingLink.Make

    init(makeLink: @escaping Nearby.MakeLink = { NearbyLink(handle: $0) }, makePairingLink: @escaping PairingLink.Make = { PairingLink(handle: $0) }) {
        self.makePairingLink = makePairingLink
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
            nearby: { nearby.devices.union(nearby.people) }
        )
        peopleRelays = PeopleRelays(
            storage: vault, changed: { await model?.load() },
            moved: { progress in if let progress { files.note(progress) } else { Task { await files.refresh() } } },
            nearby: { nearby.people }
        )
        (files.nearby, files.relay, files.peopleRelays) = (nearby, relay, peopleRelays)
        nearby.devicesChanged = {
            model?.relay.updateTransfers()
            model?.peopleRelays.updateTransfers()
        }
        nearby.askTheirRelay = { model?.peopleRelays.hurry($0) }
        nearby.askOwnRelay = { model?.relay.updateTransfers() }
        let tooLate = { files.problem = Problem(title: "Not cancelled, already received", detail: nil) }
        (relay.tooLate, peopleRelays.tooLate) = (tooLate, tooLate)
        #if os(iOS)
        SystemUploads.shared.moved = { files.noteLeft($2, of: $0, isSending: $1) }
        #endif
        model = self
    }

    var isInConflict: Bool {
        if case .ready(let identity) = stage { identity.conflict() != nil } else { false }
    }

    /// Whether a file's device can be reached now, and how.
    func reach(of file: TransferInfo) -> TransferInfo.Reach {
        if let person = file.person { return reach(of: person, for: file) }
        if file.isForAny, file.isSending { return reachOfAny(for: file) }
        guard case .ready(let identity) = stage, let (sender, receiver) = identity.ends(of: file) else { return file.isSending ? .away : .removed }
        guard sender.rules.sends, receiver.rules.receives else { return .turnedOff }
        if nearby.devices.contains(file.device) { return .nearby }
        if relay.address != nil, !sender.rules.usesRelay || !receiver.rules.usesRelay { return .onlyNearby }
        return reachThroughRelay(file)
    }

    /// Whether any of the owner's other devices can be reached, for a file that each of them can take.
    private func reachOfAny(for file: TransferInfo) -> TransferInfo.Reach {
        guard case .ready(let identity) = stage, let rules = identity.devices().first(where: \.isThisDevice)?.rules else { return .away }
        guard rules.sends else { return .turnedOff }
        // Another one that's near, or that uses the relay, doesn't help.
        let others = identity.receivers.filter { file.openers.contains($0.id) }
        guard !others.isEmpty else { return away }
        if others.contains(where: { nearby.devices.contains($0.id) }) { return .nearby }
        if relay.address != nil, !rules.usesRelay || !others.contains(where: \.rules.usesRelay) { return .onlyNearby }
        return reachThroughRelay(file)
    }

    /// Through the owner's own relay.
    private func reachThroughRelay(_ file: TransferInfo) -> TransferInfo.Reach {
        // What this device receives has to be on the relay already.
        let canUseRelay = file.isSending ? file.relayCopy != .over : file.relayCopy == .something
        guard relay.address != nil, canUseRelay else { return away }
        // The core forgets what a relay said once that one was updated.
        switch (file.isForAny ? file.refusal : relay.notTaken[file.id], relay.status) {
        case (.full, _): return .relayFull
        case (.tooLarge, _): return .tooLarge(limit: relay.usage?.largestFile)
        // Only other people's relays say so.
        case (.gone, _): return .gone
        case (nil, .online), (nil, .connecting):
            #if os(iOS)
            if relay.isCellular, !CellularRule.allows(file.id, size: file.size) { return .needsWiFi }
            #endif
            return .relay
        case (nil, .offline): return .relayOffline
        case (nil, .tooOld): return .relayTooOld
        case (nil, .refused), (nil, .unknown), (nil, .wrongTime), (nil, .turnedOff): return away
        }
    }

    /// What a person sends comes through the owner's relay, and what they get goes through theirs.
    private func reach(of person: Data, for file: TransferInfo) -> TransferInfo.Reach {
        guard case .ready(let identity) = stage, let known = people?.people.first(where: { $0.id == person }) else { return .removed }
        guard known.status == .ready else { return .paused }
        guard let rules = identity.devices().first(where: \.isThisDevice)?.rules, file.isSending ? rules.sends : rules.receives else { return .turnedOff }
        if nearby.people.contains(person) { return .nearby }
        switch file.refusal {
        case .full: return .relayFull
        case .tooLarge: return .tooLarge(limit: nil)
        case .gone: return .gone
        case nil: break
        }
        // Some of it may be at the relay that they used before, and stays there.
        let isSomewhere = file.isSending && file.relayCopy == .something
        guard isSomewhere || (file.isSending ? known.relay : relay.address) != nil else { return away }
        guard rules.usesRelay else { return .onlyNearby }
        guard file.isSending else { return reachThroughRelay(file) }
        switch peopleRelays.problems.first(where: { $0.key.person == person && (isSomewhere || $0.key.relay == known.relay) })?.value {
        case .offline, .damaged: return .relayOffline
        case .wrongTime: return .wrongTime
        case .tooOld: return .relayTooOld
        case .refused, .codeUsed, .unknown: return .unknown
        case nil: break
        }
        #if os(iOS)
        if peopleRelays.isCellular, !CellularRule.allows(file.id, size: file.size) { return .needsWiFi }
        #endif
        return .relay
    }

    /// Why nothing can go to somebody now, for before it's sent.
    func warning(about person: PersonInfo) -> String? {
        guard case .ready(let identity) = stage, person.status == .ready, !nearby.people.contains(person.id) else { return nil }
        if person.relay == nil { return nearAdvice("\(person.name) has no relay.") }
        return identity.devices().first(where: \.isThisDevice)?.rules.usesRelay == false ? nearAdvice("The relay is off for this \(deviceKind).") : nil
    }

    /// How two people get near each other. `reason` says why they have to.
    func nearAdvice(_ reason: String) -> String {
        ShownToPeople.isOn
            ? "\(reason) Open Bound near each other." : "Turn on \"Show me to people nearby\" in Settings, then open Bound near each other."
    }

    /// What to call whoever sent a file or gets it: a person, or one of the owner's devices.
    func name(of file: TransferInfo) -> String {
        if let person = file.person { return people?.people.first { $0.id == person }?.name ?? "Removed person" }
        if file.isForAny, file.isSending { return (file.status.isOver ? placeElsewhere(of: file) : nil) ?? Receiver.any.name }
        return if case .ready(let identity) = stage { identity.name(of: file.device) } else { "Removed device" }
    }

    /// The same after "Sent to" or "Not delivered to".
    func nameInNotice(of file: TransferInfo) -> String {
        file.isForAny && file.isSending && (file.elsewhere == nil || !file.status.isOver) ? "any of your devices" : name(of: file)
    }

    /// A few words about where a file is.
    func status(of file: TransferInfo) -> String {
        file.shownStatus(with: name(of: file), elsewhere: placeElsewhere(of: file), reach: reach(of: file))
    }

    /// What another of the owner's devices does or did with a file that both could take.
    func statusElsewhere(of file: TransferInfo) -> String? { file.shownElsewhere(on: placeElsewhere(of: file)) }

    private func placeElsewhere(of file: TransferInfo) -> String? {
        guard let device = file.elsewhere?.device, case .ready(let identity) = stage else { return nil }
        return identity.name(of: device)
    }

    /// Everybody that this device could send to: those nearby first, then by when something last went to
    /// them. Sending to some can be paused.
    var receivingPeople: [PersonInfo] {
        guard case .ready(let identity) = stage, identity.devices().first(where: \.isThisDevice)?.rules.sends == true, let people else { return [] }
        let sent = files.all.reduce(into: [Data: UInt64]()) { sent, file in
            if file.isSending, let person = file.person { sent[person] = max(sent[person] ?? 0, file.createdAt) }
        }
        let places = people.people.enumerated().map { place, person in
            (person: person, isNear: nearby.people.contains(person.id), sent: sent[person.id] ?? 0, place: place)
        }
        return places.sorted { one, other in
            if one.isNear != other.isNear { return one.isNear }
            return one.sent == other.sent ? one.place < other.place : one.sent > other.sent
        }.map(\.person)
    }

    /// Whether there's anybody or anything to send to.
    var canSend: Bool {
        guard case .ready(let identity) = stage else { return false }
        return !identity.receivers.isEmpty || receivingPeople.contains { $0.status == .ready }
    }

    /// Whether the owner can still say yes or no to a file.
    func asksOwner(about file: TransferInfo) -> Bool { file.asksOwner && reach(of: file) != .removed }

    private var away: TransferInfo.Reach { nearby.isCutOff ? .noWiFi : .away }

    /// The first load. A view can appear more than once.
    func loadOnce() async {
        guard !hasLoaded else { return }
        hasLoaded = true
        await load()
    }

    func load() async {
        log.debug("Opening")
        do {
            guard let opened = try await vault.open() else {
                (seenChanges, deletion) = ([:], nil)
                return stage = .new
            }
            if deletion == nil, DeletionMark.now == .asked { deletion = .stopped([]) }
            await show(opened)
        } catch {
            log.error("Opening failed", .error(error))
            stage = .failed
        }
    }

    /// iOS ends connections soon after the app leaves the screen.
    func moved(toBackground: Bool) async {
        guard toBackground != inBackground || isWoken else { return }
        (inBackground, isWoken) = (toBackground, false)
        log.debug(toBackground ? "Left the screen" : "On screen")
        if toBackground {
            #if os(iOS)
            await relay.handOver()
            peopleRelays.hurry()
            await finishMoving()
            guard inBackground else { return }
            #endif
            disconnect()
        } else if case .ready = stage {
            await load()
        }
    }

    #if os(iOS)
    /// iOS has news about uploads or downloads and gives Bound a few seconds. Saves what has come, finds
    /// out what has arrived, and hands over what's still missing.
    func wake() async {
        (inBackground, isWoken) = (false, true)
        hasLoaded = true
        await load()
        for _ in 0..<40 {
            try? await Task.sleep(for: .milliseconds(500))
            if relay.hasSettled, !relay.isBusy, peopleRelays.hasSettled, !peopleRelays.isBusy { break }
        }
    }

    /// Whether something would stand still if Bound was closed now.
    private var needsTime: Bool {
        files.isMoving || relay.isBusy || files.isWaitingForRelay && !relay.hasSettled || peopleRelays.isBusy || waitsForTheirRelay || waitsForOwnRelay
    }

    /// Whether the owner's relay has yet to answer while a file for any device waits. Until then, iOS doesn't get it.
    private var waitsForOwnRelay: Bool {
        guard relay.address != nil, relay.status == .connecting else { return false }
        return files.all.contains { $0.isForAny && $0.isSending && $0.status == .waiting && $0.relayCopy == .nothing }
    }

    /// Whether iOS doesn't have a file yet that could go to somebody's relay. That has to answer first.
    private var waitsForTheirRelay: Bool {
        guard case .ready(let identity) = stage, identity.devices().first(where: \.isThisDevice)?.rules.usesRelay == true else { return false }
        return files.all.contains { file in
            guard file.isSending, file.status == .waiting, file.relayCopy != .everything, file.refusal == nil, let person = file.person,
                  let relay = people?.people.first(where: { $0.id == person && $0.status == .ready })?.relay else { return false }
            return !SystemUploads.shared.isUploading(file.id) && !peopleRelays.problems.keys.contains { $0.person == person && $0.relay == relay }
        }
    }

    /// Before the share sheet goes: iOS carries on with whatever it has by then.
    func handOver() async {
        for _ in 0..<50 where waitsForOwnRelay { try? await Task.sleep(for: .milliseconds(100)) }
        await relay.handOver()
        peopleRelays.hurry()
        for _ in 0..<50 where waitsForTheirRelay { try? await Task.sleep(for: .milliseconds(100)) }
    }

    /// Sends or gets a file that waited for Wi-Fi.
    func goOnNow(_ file: TransferInfo) {
        CellularRule.makeException(for: file.id)
        SystemUploads.shared.takeBack(file.id)
        if file.isSending, let person = file.person { peopleRelays.retry(person) } else { relay.goOnNow() }
    }

    /// The owner changed how much may go over a cellular network.
    func cellularChanged() {
        SystemUploads.shared.takeBackAll()
        relay.goOnNow()
        peopleRelays.retryAll()
    }

    /// Lets a file that's on its way go on for as long as iOS allows, usually about 30 seconds.
    private func finishMoving() async {
        guard needsTime else { return }
        let time = BorrowedTime()
        // The share sheet can use this too. iOS counts the time for as long as the block runs.
        ProcessInfo.processInfo.performExpiringActivity(withReason: "Finishing a file") { isOver in
            if isOver { time.end() } else { time.wait() }
        }
        while !time.isOver, inBackground, needsTime { try? await Task.sleep(for: .milliseconds(250)) }
        // A file may only just have become ready.
        if inBackground { await relay.handOver() }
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
        if case .ready(let identity) = stage, identity.devices().count >= mostDevices() {
            return problem = Problem(title: "Not added, \(mostDevices()) devices at most", detail: "Remove one that you no longer use.")
        }
        guard case .ready(let identity) = stage, let party = try? PairingParty.existing(identity: identity) else { return }
        startPairing(.ownDevice, isSetup: !identity.hadOthers()) { party }
    }

    /// Adds this device to an identity on another one.
    func join(named name: String) async {
        await run("Not added") {
            let party = try await self.vault.prepareToJoin(named: name)
            self.startPairing(.thisDevice) { party }
        }
    }

    /// Finds the owner's identity at their relay, given the recovery words. Throws `RecoveryError`.
    func findIdentity(words: String, address: String) async throws -> FoundIdentity? {
        guard !busy else { return nil }
        busy = true
        defer { busy = false }
        let recovery = try Recovery.start(words: words, address: address)
        while true {
            let request = try recovery.request(now: UInt64(Date.now.timeIntervalSince1970))
            guard let answer = try? await RelayWeb.shared.send(request) else { throw RecoveryError.Offline }
            if let found = try recovery.answered(status: answer.status, body: answer.body) { return found }
        }
    }

    /// Joins the identity again, and removes the devices that are lost. The owner confirms once.
    func recover(_ found: FoundIdentity, named name: String, removing lost: [OldDevice]) async {
        await run("Not recovered") {
            let context = try await confirmOwner("get your devices back")
            let (opened, hasFailed) = try await self.vault.rejoin(found, named: name, removing: lost.map(\.id), confirmed: context)
            self.hasRecovered = true
            await self.show(opened)
            // The owner's people come from the relay, and are asked about first.
            for _ in 0..<40 where self.relay.address != nil && !self.relay.hasSettled && self.people?.needsCheck != true {
                try? await Task.sleep(for: .milliseconds(250))
            }
            if hasFailed { self.problem = Problem(title: "Not all removed", detail: "Open each lost device in your list, then remove it.") }
        }
    }

    func finishRecovery() {
        hasRecovered = false
    }

    /// Removes one of the owner's other devices. Returns whether it's gone.
    func remove(_ device: DeviceInfo) async -> Bool {
        var removed = false
        await run("Not removed") {
            let context = try await confirmOwner("remove \(device.shownName)")
            await self.show(try await self.vault.remove(device.id, confirmed: context))
            removed = true
        }
        return removed
    }

    /// Changes what another device may do. The other devices follow once they hear of it.
    func limit(_ device: DeviceInfo, to rules: DeviceRules) async {
        await run("Not changed") {
            let context = try await confirmOwner("change \(device.shownName)")
            await self.show(try await self.vault.limit(device.id, to: rules, confirmed: context))
        }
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
            #if os(iOS)
            await self.relay.stopNotifying()
            #endif
            self.disconnect()
            try await self.vault.leave()
            #if os(iOS)
            SystemUploads.shared.takeBackAll()
            UNUserNotificationCenter.current().removeAllDeliveredNotifications()
            #endif
            self.files.forgetAll()
            self.stage = .new
        }
    }

    /// Deletes the owner's identity at every relay that may have it, and then everything here.
    func deleteIdentity() async {
        await run("Not deleted") {
            let context = try await confirmOwner("delete your identity")
            try await self.deleteIdentity(confirmed: context)
        }
    }

    /// The relays come first, as that takes the keys.
    func deleteIdentity(confirmed context: sending LAContext) async throws {
        DeletionMark.now = .asked
        deletion = .running
        await stopEverything()
        do {
            let left = try await vault.deleteAtRelays(confirmed: context)
            guard left.isEmpty else { return deletion = .stopped(left) }
        } catch {
            deletion = .stopped([])
            throw error
        }
        try await erase()
    }

    /// Doesn't wait for relays that can't be asked.
    func deleteOnlyHere() async {
        await run("Not deleted") {
            _ = try await confirmOwner("delete your identity")
            try await self.erase()
        }
    }

    /// Keeps the identity, or what's left of it.
    func stopDeleting() async {
        guard !busy else { return }
        (DeletionMark.now, deletion) = (nil, nil)
        await load()
    }

    /// Leaves nothing of the owner on this device but the files that were saved. Bound is as if new then.
    func erase() async throws {
        await stopEverything()
        PickedFile.discardLeftovers()
        // Tests on a Mac share these with the owner's own Bound.
        var isOwn = true
        #if os(macOS)
        isOwn = profile == nil
        if isOwn { try? await SMAppService.mainApp.unregister() }
        #endif
        if isOwn { UNUserNotificationCenter.current().removeAllDeliveredNotifications() }
        do { try await vault.erase() } catch {
            // Opening Bound again goes on with it.
            deletion = nil
            stage = .failed
            throw error
        }
        files.forgetAll()
        (people, addedPerson, asksOwnName, words) = (nil, nil, false, nil)
        (justAdded, offersRelay, hasRecovered, recoveryKeySaved) = (nil, false, false, true)
        (seenChanges, deletion, stage) = ([:], nil, .new)
    }

    private func stopEverything() async {
        disconnect()
        #if os(iOS)
        // Also what an earlier launch or the share sheet began.
        _ = await SystemUploads.shared.transfers()
        SystemUploads.shared.takeBackAll()
        #endif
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

    /// After the relay step, whether or not a relay was added.
    func finishSetup() {
        offersRelay = false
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
        case .tooOld: Problem(title: "Not added, relay too old", detail: "Update your relay, then get a new code from it.")
        case .refused, .damaged, .unknown: Problem(title: "Not added, relay refused", detail: nil)
        }
    }

    func addPerson() {
        guard case .ready(let identity) = stage, identity.canChangeDevices() else { return }
        guard !isInConflict else { return problem = Problem(title: "Sending paused, devices changed twice", detail: nil) }
        guard people?.ownName != nil else { return asksOwnName = true }
        startPairing(.person) { [vault] in
            try await vault.withPeople { try PairingParty.person(identity: $0, store: $1, signer: $2) }
        }
    }

    /// Changes what other people call the owner. Goes on with adding somebody, if that asked for it.
    func setOwnName(_ name: String) async -> Bool {
        let isChanged = await changePeople("Not saved") { try $0.setOwnName(store: $1, signer: $2, name: name) }
        if isChanged, asksOwnName {
            asksOwnName = false
            addPerson()
        }
        return isChanged
    }

    func stopAskingOwnName() { asksOwnName = false }

    /// Calls a person something else on the owner's devices, or by their own name again.
    func rename(_ person: PersonInfo, to name: String?) async -> Bool {
        await changePeople("Not saved") { try $0.renamePerson(store: $1, signer: $2, person: person.id, name: name) }
    }

    func useNewName(of person: PersonInfo) async {
        _ = await changePeople("Not saved") { try $0.useNewName(store: $1, signer: $2, person: person.id) }
    }

    /// It takes no Face ID, Touch ID or passcode, so that it's quick.
    func remove(_ person: PersonInfo) async -> Bool {
        await changePeople("Not removed") { try $0.removePerson(store: $1, signer: $2, person: person.id) }
    }

    /// Keeps everybody who was added by a device that's gone or limited now.
    func approvePeople() async {
        await run("Not kept") {
            let context = try await confirmOwner("keep these people")
            try await self.vault.approvePeople(confirmed: context)
            await self.load()
        }
    }

    /// After a recovery, keeps everybody who's shown. Files can go to them and come from them again.
    func keepPeople() async {
        guard let shown = people?.people.map(\.id) else { return }
        await run("Not kept") {
            if try await self.vault.needsApproval() {
                let context = try await confirmOwner("keep these people")
                try await self.vault.approvePeople(confirmed: context)
            }
            do {
                try await self.vault.withPeople { try $0.peopleChecked(store: $1, signer: $2, seen: shown) }
            } catch BoundError.Changed {
                // There's somebody whom the owner hasn't seen yet. They're shown now.
            }
            await self.load()
        }
    }

    func finishAddingPerson() { addedPerson = nil }

    /// The newest of a person's devices that the owner hasn't seen yet, but first one that came with the
    /// recovery key.
    func newDevice(of person: PersonInfo) -> PersonDeviceChange? {
        guard let seen = seenChanges[person.id] else { return nil }
        let new = person.changes.filter { !seen.contains($0.mark) }
        return new.last { $0.kind == .addedWithRecoveryKey } ?? new.last { $0.kind == .added }
    }

    func sawChanges(of person: PersonInfo) {
        if seenChanges[person.id] != nil { seenChanges[person.id] = person.changes.map(\.mark) }
    }

    /// When a person was added, if another one has the same name.
    func whenAdded(_ person: PersonInfo) -> String? {
        let hasSameName = people?.people.contains { $0.id != person.id && $0.name.localizedCaseInsensitiveCompare(person.name) == .orderedSame } == true
        return hasSameName ? "Added \(shownDate(person.added))" : nil
    }

    private func changePeople(_ failure: StaticString, _ act: @escaping @Sendable (Identity, BoundStore, OwnSigner) throws -> Void) async -> Bool {
        var isDone = false
        await run(failure) {
            try await self.vault.withPeople(act)
            await self.load()
            isDone = true
        }
        return isDone
    }

    /// Also makes new keys for people if a device was removed, so it comes before the other devices hear
    /// about that.
    private func loadPeople() async {
        do {
            let people = try await vault.withPeople { try $0.people(store: $1, signer: $2) }
            peopleReads += 1
            // What was there from the start isn't news.
            seenChanges = Dictionary(uniqueKeysWithValues: people.people.map { ($0.id, seenChanges[$0.id] ?? $0.changes.map(\.mark)) })
            self.people = people
        } catch {
            log.error("People not listed", .error(error))
        }
    }

    /// The new device didn't replace another, or the owner has removed that one.
    func finishAdding() { justAdded = nil }

    func stopPairing() {
        guard let stopped = pairing else { return }
        stopped.cancel()
        pairing = nil
        // The device or person may be saved already.
        if stopped.purpose != .thisDevice { Task { await load() } }
    }

    private func startPairing(_ purpose: PairingModel.Purpose, isSetup: Bool = false, _ makeParty: @escaping () async throws -> PairingParty) {
        var before: Set<Data> = []
        if case .ready(let identity) = stage { before = Set(identity.devices().map(\.id)) }
        pairing = PairingModel(purpose, vault: vault, makeLink: makePairingLink, makeParty: makeParty) { [weak self] person in
            Task {
                await self?.load()
                self?.addedPerson = person
                // This device and one other could hardly have been replaced.
                if purpose == .ownDevice, before.count > 1, case .ready(let identity) = self?.stage {
                    self?.justAdded = identity.devices().first { !before.contains($0.id) }
                }
                guard let self else { return }
                if isSetup, self.recoveryKeySaved, self.relay.address == nil, case .ready = self.stage { self.offersRelay = true }
                self.pairing = nil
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
        peopleRelays.stop()
    }

    private func show(_ opened: Vault.Opened) async {
        recoveryKeySaved = opened.recoveryKeySaved
        guard !opened.identity.isRemoved() else {
            disconnect()
            (people, addedPerson, asksOwnName) = (nil, nil, false)
            return stage = .removed
        }
        await loadPeople()
        stage = .ready(opened.identity)
        await files.refresh()
        // Until that's settled, nothing may go to a relay or come from it. The owner can also begin it during each wait here.
        guard deletion == nil else { return }
        if let signer = try? await vault.signer(), !inBackground, deletion == nil {
            relay.use(opened.identity, signer: signer)
            peopleRelays.use(opened.identity, signer: signer, people: Set(people?.people.map(\.id) ?? []))
        }
        // With no other device ever, and no people, there's nobody to look for, and no reason to ask for
        // Local Network. A removed device still has to hear about it.
        let hasOthers = opened.identity.hadOthers() || people?.people.isEmpty == false
        guard hasOthers, !inBackground, !isWoken else { return nearby.stop() }
        let known = ShownToPeople.isOn ? await nearbyPeople() : nil
        if let signer = try? await vault.signer(), let transfers = try? await vault.transfers(), !inBackground, deletion == nil {
            nearby.use(opened.identity, signer: signer, transfers: transfers, people: known)
        }
    }

    private func nearbyPeople() async -> NearbyPeople? {
        do { return try await vault.withPeople { try $0.nearbyPeople(store: $1, signer: $2) } } catch {
            log.error("Not looking for people", .error(error))
            return nil
        }
    }

    private func run(_ failure: StaticString, _ work: () async throws -> Void) async {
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
    static func problem(_ failure: StaticString, _ error: Error, _ log: Log) -> Problem {
        switch error {
        case PresenceError.noPasscode:
            return Problem(title: "\(failure), no passcode", detail: "Set a passcode in Settings, then try again.")
        case BoundError.DiskFull:
            return Problem(title: "\(failure), storage full", detail: nil)
        default:
            log.error(failure, .error(error))
            return Problem(title: "\(failure)", detail: "Restart this \(deviceKind), then try again.")
        }
    }
}

/// Whether people nearby can see this device, and it looks for them. Each device has its own setting, and
/// the share sheet follows it.
enum ShownToPeople {
    static let setting = "shownToPeople" + (profile.map { "-\($0)" } ?? "")
    static var isOn: Bool { Lifetime.settings?.object(forKey: setting) as? Bool ?? true }
}

private extension PersonDeviceChange {
    /// Tells it apart from the others. Settling two histories can replace some of them, so their number says
    /// too little.
    var mark: String { "\(kind) \(time)" }
}

private enum SeenChanges {
    /// `Vault.erase` knows it too.
    private static let key = "seenDevices" + (profile.map { "-\($0)" } ?? "")

    static var saved: [Data: [String]] {
        get { (UserDefaults.standard.dictionary(forKey: key) as? [String: [String]] ?? [:]).reduce(into: [:]) { $0[Data(base64Encoded: $1.key) ?? Data()] = $1.value } }
        set {
            // The share sheet has a place of its own, which the app can't clear. It doesn't show them.
            guard deviceInbox.canReceive, !newValue.isEmpty else { return UserDefaults.standard.removeObject(forKey: key) }
            UserDefaults.standard.set(Dictionary(uniqueKeysWithValues: newValue.map { ($0.key.base64EncodedString(), $0.value) }), forKey: key)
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
