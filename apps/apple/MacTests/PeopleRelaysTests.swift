import LocalAuthentication
import Network
import SwiftUI
import UserNotifications
import XCTest
@testable import Bound

/// Two owners, each with a relay of their own. The Mac and its iPhone are Ana's, and Sam is somewhere else.
final class PeopleRelaysTests: TwoDevicesTestCase {
    private var sam: OtherDevice!
    private var samID: Data!
    private var theirPlace = ""
    private var identity: Identity {
        guard case .ready(let identity) = model.stage else { preconditionFailure() }
        return identity
    }
    private var person: PersonInfo { model.people!.people.first { $0.id == samID }! }
    /// Each code is good for one owner.
    private static var used = ["THEIR": 0, "PEOPLE": 0]

    override func setUp() async throws {
        theirPlace = try XCTUnwrap(ProcessInfo.processInfo.environment["BOUND_TEST_THEIR_RELAY"] ?? "")
        guard !theirPlace.isEmpty else { throw XCTSkip("Run it with with-relay.sh.") }
        try await super.setUp()
        try await wait(for: "the other device") { !self.model.nearby.devices.isEmpty }
        FolderInbox.settings.set(true, forKey: FolderInbox.Setting.isChosen)
    }

    override func tearDown() async throws {
        if !theirPlace.isEmpty { setenv("BOUND_TEST_THEIR_RELAY", theirPlace, 1) }
        guard model != nil else { return }
        sam?.stop()
        try await super.tearDown()
    }

    /// Ana has no relay, and Sam's phone is off when she sends.
    func testSendThroughTheirRelay() async throws {
        try await meetSam()
        XCTAssertEqual(person.relay, "theirs.example")
        XCTAssertNil(model.relay.address)
        sam.leaveRelays()

        let lease = try write(3_000_000, as: "Lease.pdf")
        try await send(lease)
        XCTAssertEqual(model.status(of: sent("Lease.pdf")), "Sending")
        try await wait(for: "the relay to have it") { self.sent("Lease.pdf").isSent }
        XCTAssertEqual(model.status(of: sent("Lease.pdf")), "Sent")
        try await take("110-sent", fileScreen("Lease.pdf"))
        try await take("111-person", AnyView(NavigationStack { PeopleStep.person(samID).screen }))

        // Now the Mac is off.
        await model.moved(toBackground: true)
        try sam.useRelays()
        try await wait(for: "the question") { self.sam.files.first?.status == .waiting }
        XCTAssertNil(sam.content(of: "Lease.pdf"))
        try sam.accept(sam.files[0])
        try await wait(for: "the file") { self.sam.content(of: "Lease.pdf") != nil && self.sam.files.first?.relayCopy == .over }
        XCTAssertEqual(sam.content(of: "Lease.pdf"), try Data(contentsOf: lease))
        XCTAssertEqual(sent("Lease.pdf").status, .waiting)

        await model.moved(toBackground: false)
        try await wait(for: "the receipt") { self.sent("Lease.pdf").status == .delivered }
        XCTAssertEqual(model.status(of: sent("Lease.pdf")), "Delivered")
    }

    /// Both ask, and only the one that's chosen gets it. Files go to the relay of whoever gets them.
    func testReceiveOnOneOfTwoDevices() async throws {
        try await meetSamWithTwoDevices()
        var posted: [UNNotificationRequest] = []
        let notices = Notices(files: model.files, open: {}, isWindowOpen: { false }, post: { posted.append($0) })
        model.files.refreshed = { notices.update(name: self.model.name) }
        await model.files.refresh()

        for name in ["One.pdf", "Two.pdf", "Three.pdf"] {
            _ = try sam.send(write(500_000, as: name), to: identity.id(), mediaType: "application/pdf")
        }
        try await wait(for: "both to ask") { self.model.files.waiting.count == 3 && self.phone.files.count { $0.status == .waiting } == 3 }
        XCTAssertEqual(Set(posted.map(\.content.title)), ["From Sam"])
        try await wait(for: "Sam's phone to know") { self.sam.files.count { $0.relayCopy == .everything } == 3 }
        // From here on, only through the relay.
        phone.goAway()
        try await take("112-waiting", files)

        await model.files.accept(received("One.pdf"))
        try await wait(for: "the file") { self.exists("One.pdf") }
        XCTAssertEqual(try Data(contentsOf: saved("One.pdf")).count, 500_000)
        try await wait(for: "the phone to hear") { self.phone.files.first { $0.name == "One.pdf" }?.elsewhere?.state == .saved }
        XCTAssertNil(phone.content(of: "One.pdf"))

        try phone.accept(phone.files.first { $0.name == "Two.pdf" }!)
        try await wait(for: "the phone to have it") { self.phone.content(of: "Two.pdf") != nil }
        try await wait(for: "the Mac to hear") { self.model.status(of: self.received("Two.pdf")) == "Saved on My iPhone" }
        XCTAssertFalse(exists("Two.pdf"))

        try phone.decline(phone.files.first { $0.name == "Three.pdf" }!)
        try await wait(for: "the Mac to hear") { self.model.status(of: self.received("Three.pdf")) == "Declined on My iPhone" }
        XCTAssertTrue(model.files.waiting.isEmpty)
        try await take("113-elsewhere", files)
        try await wait(for: "Sam to hear") {
            self.sam.files.count { $0.status == .delivered } == 2 && self.sam.files.first { $0.name == "Three.pdf" }?.status == .declined
        }
    }

    func testAcceptTwiceAtTheSameMoment() async throws {
        try await meetSamWithTwoDevices()
        phone.goAway()
        func onPhone() -> TransferInfo? { phone.files.first { $0.name == "Lease.pdf" } }
        _ = try sam.send(write(2_000_000, as: "Lease.pdf"), to: identity.id(), mediaType: "application/pdf")
        try await wait(for: "both to ask") { self.model.files.waiting.count == 1 && onPhone()?.status == .waiting }
        let mine = Task { await model.files.accept(model.files.waiting[0]) }
        try phone.accept(XCTUnwrap(onPhone()))
        await mine.value
        let (macHasIt, phoneHasIt) = ({ self.exists("Lease.pdf") }, { self.phone.content(of: "Lease.pdf") != nil })
        try await wait(for: "one to have it") { macHasIt() || phoneHasIt() }
        try await wait(for: "Sam to hear") { self.sam.files.first { $0.name == "Lease.pdf" }?.status == .delivered }
        try await Task.sleep(for: .seconds(2))
        XCTAssertNotEqual(macHasIt(), phoneHasIt())
        let elsewhere = macHasIt() ? onPhone()?.elsewhere : received("Lease.pdf").elsewhere
        XCTAssertEqual(elsewhere?.state, .saved)
    }

    /// It's at the relay already when Sam comes home, and he wants it.
    func testAFileThatIsAtTheRelayGoesDirectly() async throws {
        try await meetSam()
        try await send(write(1_000_000, as: "Lease.pdf"))
        try await wait(for: "the question") { self.sent("Lease.pdf").isSent && self.sam.files.first?.status == .waiting }
        sam.leaveRelays()
        try sam.meetOthers(makeLink: network.makeLink)
        try await wait(for: "them to see each other") { self.model.nearby.people == [self.samID] && !self.sam.peopleNearby.isEmpty }
        try sam.accept(sam.files[0])
        try await wait(for: "the file", seconds: 15) { self.sam.content(of: "Lease.pdf") != nil }
        try await wait(for: "the receipt") { self.sent("Lease.pdf").status == .delivered }
        try sam.useRelays()
        try await Task.sleep(for: .seconds(3))
        XCTAssertEqual(sam.files.count, 1)
        XCTAssertNil(sam.content(of: "Lease (2).pdf"))
    }

    func testCancelInTimeAndTooLate() async throws {
        try await meetSam()
        for name in ["Early.pdf", "Late.pdf"] { try await send(write(1000, as: name)) }
        try await wait(for: "both questions") { self.sam.files.count { $0.status == .waiting } == 2 }
        try await wait(for: "both to be sent") { self.sent("Early.pdf").isSent && self.sent("Late.pdf").isSent }
        await model.files.cancel(sent("Early.pdf"))
        try await wait(for: "the relay to hear") { self.model.status(of: self.sent("Early.pdf")) == "Cancelled" }
        try await wait(for: "Sam to hear") { self.sam.files.first { $0.name == "Early.pdf" }?.relayCopy == .over }

        // Sam gets it while the Mac has no connection, and so doesn't know.
        await model.moved(toBackground: true)
        try sam.accept(sam.files.first { $0.name == "Late.pdf" }!)
        try await wait(for: "the file") { self.sam.content(of: "Late.pdf") != nil && self.sam.files.first { $0.name == "Late.pdf" }?.relayCopy == .over }
        await model.files.cancel(sent("Late.pdf"))
        XCTAssertNil(model.files.problem)
        await model.moved(toBackground: false)
        try await wait(for: "the answer") { self.model.files.problem?.title == "Not cancelled, already received" }
        try await wait(for: "the receipt") { self.sent("Late.pdf").status == .delivered }
    }

    /// Their relay takes 60 MB from one person here, and leaves about as much again for notes.
    func testAFullRelayAndAFileThatIsTooLarge() async throws {
        try await meetSam()
        try await send(write(70_000_000, as: "Huge.mov"))
        try await wait(for: "the refusal") { self.model.status(of: self.sent("Huge.mov")) == "Not sent, too large" }
        try await take("114-too-large", fileScreen("Huge.mov"))
        // The relay takes 60 MB from Ana, and keeps 128 MiB free for her notes, which files can use too.
        for name in ["First.mov", "Another.mov", "Third.mov", "Fourth.mov"] {
            try await send(write(45_000_000, as: name))
            try await wait(for: "the file to be sent") { self.sent(name).isSent }
        }
        try await send(write(45_000_000, as: "Second.mov"))
        try await wait(for: "the refusal") { self.model.status(of: self.sent("Second.mov")) == "Not sent, Sam's relay is full" }
        try await take("115-full", fileScreen("Second.mov"))
        model.peopleRelays.retry(samID)
        try await Task.sleep(for: .seconds(2))
        XCTAssertEqual(model.status(of: sent("Second.mov")), "Not sent, Sam's relay is full")

        // Nobody has to do anything once there's room.
        try sam.accept(sam.files.first { $0.name == "First.mov" }!)
        try await wait(for: "the second", seconds: 60) { self.sent("Second.mov").isSent }
        XCTAssertEqual(sent("First.mov").status, .delivered)

        // What the relay doesn't take still goes directly.
        try sam.meetOthers(makeLink: network.makeLink)
        try await wait(for: "the large one") { self.sam.files.contains { $0.name == "Huge.mov" && $0.status == .waiting } }
        XCTAssertEqual(model.status(of: sent("Huge.mov")), "Sending")
    }

    func testTheirRelayIsOffline() async throws {
        try await meetSam()
        setenv("BOUND_TEST_THEIR_RELAY", "http://localhost:9", 1)
        try await send(write(1000, as: "Lease.pdf"))
        try await wait(for: "the loss to be noticed") { self.model.status(of: self.sent("Lease.pdf")) == "Not sent, Sam's relay is offline" }
        try await take("116-offline", fileScreen("Lease.pdf"))
        setenv("BOUND_TEST_THEIR_RELAY", theirPlace, 1)
        try await wait(for: "another try", seconds: 90) { self.sent("Lease.pdf").isSent }
    }

    func testSamRemovedAna() async throws {
        try await meetSam()
        try await send(write(1000, as: "Lease.pdf"))
        try await wait(for: "the question") { self.sent("Lease.pdf").isSent && self.sam.files.count == 1 }
        try sam.remove(identity.id())
        try await wait(for: "the hint") { self.model.status(of: self.sent("Lease.pdf")) == "Not sent, no longer available" }
        XCTAssertTrue(sam.files.isEmpty)
        try await take("117-gone", fileScreen("Lease.pdf"))
    }

    /// Ana hears it before she sends. Once Sam has a relay, the file goes there.
    func testSomebodyWithoutARelay() async throws {
        (samID, sam) = try await addSam()
        let warning = "Sam has no relay. Open Bound near each other."
        XCTAssertEqual(model.warning(about: person), warning)
        let lease = try write(1000, as: "Lease.pdf")
        let picked = try await PickedFile.chosen(lease)
        try await capture("118", [("send-to", AnyView(SendView(files: [picked], identity: identity, first: .person(person)) {}), CGSize(width: 480, height: 560))])
        picked.discard()
        FolderInbox.settings.set(false, forKey: ShownToPeople.setting)
        XCTAssertEqual(model.warning(about: person), "Turn on \"Show me to people nearby\" in Settings, then open Bound near each other.")
        FolderInbox.settings.removeObject(forKey: ShownToPeople.setting)
        try await send(lease)
        XCTAssertEqual(model.status(of: sent("Lease.pdf")), "Not sent, Sam not nearby")

        try sam.meetOthers(makeLink: network.makeLink)
        try await wait(for: "them to see each other") { self.model.nearby.people == [self.samID] }
        XCTAssertNil(model.warning(about: person))
        try await wait(for: "the question") { self.sam.files.first?.status == .waiting }
        try await sam.useRelay(code("THEIR"))
        try sam.useRelays()
        try await wait(for: "the news") { self.person.relay == "theirs.example" }
        sam.goAway()
        try await wait(for: "the relay to have it", seconds: 60) { self.sent("Lease.pdf").isSent }
    }

    /// Nothing but the relay connects the owner's devices here.
    func testOwnDevicesShareTheListThroughTheirRelay() async throws {
        try await useOwnRelay()
        try phone.useOnlyRelay()
        try await wait(for: "the phone") { self.phone.isOnline && self.model.nearby.devices.isEmpty }
        (samID, sam) = try await addSam()
        try await wait(for: "the phone to have Sam") { self.phone.people?.people.map(\.name) == ["Sam"] }
        try phone.rename(samID, to: "Samuel")
        try await wait(for: "the new name") { self.person.name == "Samuel" }
        let removed = await model.remove(person)
        XCTAssertTrue(removed)
        try await wait(for: "the phone to forget them") { self.phone.people?.people.isEmpty == true }
    }

    /// Ana has no relay, and the two don't meet, so she reads it at the old one.
    func testSamChangesHisRelay() async throws {
        try await meetSam()
        try await send(write(1000, as: "Before.pdf"))
        try await wait(for: "the question") { self.sent("Before.pdf").isSent && self.sam.files.count == 1 }
        try await sam.useRelay(code("PEOPLE"))
        try await wait(for: "the news", seconds: 60) { self.person.relay == "relay.example" }
        XCTAssertEqual(model.status(of: sent("Before.pdf")), "Sent")
        try await take("121-new-relay", AnyView(NavigationStack { PeopleStep.person(samID).screen }))
        try await send(write(1000, as: "After.pdf"))
        try await wait(for: "the next question") { self.sam.files.contains { $0.name == "After.pdf" && $0.status == .waiting } }
        try sam.accept(sam.files.first { $0.name == "After.pdf" }!)
        try await wait(for: "the receipt") { self.sent("After.pdf").status == .delivered }

        // Then he has none, which both of the others say. What's at the first still is, and the next waits here.
        try sam.stopUsingRelay()
        try await wait(for: "that he has none", seconds: 60) { self.person.relay == nil }
        XCTAssertEqual(model.warning(about: person), "Sam has no relay. Open Bound near each other.")
        try await take("122-only-nearby", AnyView(NavigationStack { PeopleStep.person(samID).screen }))
        try await send(write(1000, as: "Last.pdf"))
        XCTAssertEqual(model.status(of: sent("Last.pdf")), "Not sent, Sam not nearby")
        XCTAssertEqual(model.status(of: sent("Before.pdf")), "Sent")
        try sam.meetOthers(makeLink: network.makeLink)
        try await wait(for: "the last question") { self.sam.files.contains { $0.name == "Last.pdf" && $0.status == .waiting } }
        for name in ["Before.pdf", "Last.pdf"] { try sam.accept(sam.files.first { $0.name == name }!) }
        try await wait(for: "both") { self.sent("Before.pdf").status == .delivered && self.sent("Last.pdf").status == .delivered }
    }

    /// The connection breaks off while the relay waits with its answer. The system then sends the same request
    /// again by itself, which the relay refuses.
    func testTheRelayIsBackAfterAMoment() async throws {
        let place = try XCTUnwrap(ProcessInfo.processInfo.environment["BOUND_TEST_RELAY"]), relay = try SlowRelay(to: place)
        setenv("BOUND_TEST_RELAY", relay.address, 1)
        defer {
            setenv("BOUND_TEST_RELAY", place, 1)
            relay.stop()
        }
        try await useOwnRelay()
        phone.goAway()
        try phone.useOnlyRelay()
        try await wait(for: "both to be there") { self.phone.isOnline && self.model.nearby.devices.isEmpty }
        // A request for news waits there now.
        try await Task.sleep(for: .seconds(1))
        relay.turn(off: true)
        relay.turn(off: false)
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(model.relay.status, .online, "one lost connection is normal")
        XCTAssertTrue(phone.isOnline)
        _ = try phone.send(write(1000, as: "Lease.pdf"), mediaType: "application/pdf")
        try await wait(for: "the question") { self.model.files.waiting.count == 1 }
    }

    /// The iPhone changes the owner's relay and goes away, so only the Mac can say so at the old one.
    func testEveryDeviceSaysThatTheRelayChanged() async throws {
        try await useOwnRelay()
        try await meetSam()
        XCTAssertEqual(farewells, [])
        _ = try sam.send(write(1000, as: "Lease.pdf"), to: identity.id(), mediaType: "application/pdf")
        try await wait(for: "the question") { self.model.files.waiting.count == 1 }
        XCTAssertEqual(sam.people?.people[0].relay, "relay.example")

        // The old relay can't be reached.
        let ourPlace = try XCTUnwrap(ProcessInfo.processInfo.environment["BOUND_TEST_RELAY"])
        let dead = try OneAnswer("HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n")
        defer {
            setenv("BOUND_TEST_RELAY", ourPlace, 1)
            dead.stop()
        }
        // Sam looks there too, with another header.
        func asks() -> Int { dead.asked.count { $0.contains("Bound-Request") } }
        setenv("BOUND_TEST_RELAY", dead.address, 1)
        try await phone.useRelay(code("THEIR"))
        try await wait(for: "the new relay") { self.model.relay.address == "theirs.example" && self.model.relay.status == .online }
        try await wait(for: "the old one to fail") { asks() > 0 && !self.model.relay.isBusy }
        let next = try XCTUnwrap(farewells.first)
        XCTAssertEqual(farewells.count, 1)
        XCTAssertGreaterThan(next, .now + 550)
        XCTAssertLessThan(next, .now + 601)

        // It's left alone for 10 minutes, whatever happens.
        let asked = asks()
        await model.load()
        try await restart()
        try await wait(for: "the new relay") { self.model.relay.status == .online }
        try await Task.sleep(for: .seconds(2))
        XCTAssertEqual(asks(), asked)
        XCTAssertEqual(farewells, [next])

        // They're over, and it's back.
        setenv("BOUND_TEST_RELAY", ourPlace, 1)
        let vault = model.vault
        vault.keepFarewells(vault.farewells().mapValues { _ in .now })
        await model.load()
        try await wait(for: "it to be said") { self.farewells == [.distantFuture] }
        try await wait(for: "Sam to read it", seconds: 60) { self.sam.people?.people[0].relay == "theirs.example" }

        // Once is enough.
        setenv("BOUND_TEST_RELAY", dead.address, 1)
        try await restart()
        try await wait(for: "the new relay") { self.model.relay.status == .online }
        try await Task.sleep(for: .seconds(2))
        XCTAssertEqual(asks(), asked)
    }

    /// Sam lost his phone, and gets everything back with his recovery key.
    func testADeviceAddedWithTheRecoveryKey() async throws {
        try await meetSam()
        try await send(write(1000, as: "Lease.pdf"))
        try await wait(for: "the question") { self.sam.files.count == 1 }
        let new = try OtherDevice()
        defer { new.stop() }
        try await new.recover(sam.words, at: "theirs.example", named: "New phone")
        try new.useRelays()
        try await wait(for: "the news", seconds: 90) { self.person.devices == 2 }
        XCTAssertEqual(model.newDevice(of: person)?.kind, .addedWithRecoveryKey)
        try await take("123-recovery-key", AnyView(NavigationStack { PeopleStep.person(samID).screen }))
        try await take("124-changes", AnyView(NavigationStack { PeopleStep.changes(samID).screen }))
    }

    /// Ana lost all her devices, and this Mac came back with the recovery key. Her relay has Kim and Sam.
    private func recoverWithPeople() async throws {
        let lost = try OtherDevice(person: "Ana", makePairingLink: table.makeLink)
        defer { lost.stop() }
        try await lost.useRelay(code("PEOPLE"))
        for name in ["Kim", "Sam"] { try await lost.add(OtherDevice(person: name, makePairingLink: table.makeLink)) }
        try lost.useRelays()
        try await wait(for: "the relay") { lost.isOnline }
        try await Task.sleep(for: .seconds(2))
        lost.leaveRelays()

        await model.moved(toBackground: true)
        let answer = try await model.findIdentity(words: lost.words, address: "relay.example")
        let found = try XCTUnwrap(answer)
        try await model.vault.leave()
        // Nobody can confirm it here, so this goes around the screens.
        _ = try await model.vault.rejoin(found, named: "New Mac", removing: found.devices().map(\.id), confirmed: LAContext())
        await model.moved(toBackground: false)
        try await wait(for: "the question") { self.model.people?.needsCheck == true }
        XCTAssertEqual(model.people?.people.map(\.name), ["Kim", "Sam"])
    }

    func testPeopleWaitAfterARecoveryUntilTheOwnerLookedThroughThem() async throws {
        try await recoverWithPeople()
        try await take("125-check-people", AnyView(CheckPeopleView()))
        try await model.vault.approvePeople(confirmed: LAContext())
        try await restart()
        XCTAssertEqual(model.people?.needsCheck, true)
        XCTAssertEqual(model.receivingPeople.map(\.status), [.needsApproval, .needsApproval])
        XCTAssertFalse(model.canSend)

        let isRemoved = await model.remove(model.people!.people[0])
        XCTAssertTrue(isRemoved)
        XCTAssertEqual(model.people?.needsCheck, true)
        await model.keepPeople()
        XCTAssertNil(model.problem)
        XCTAssertEqual(model.people?.needsCheck, false)
        XCTAssertEqual(model.people?.people.map(\.name), ["Sam"])
        XCTAssertTrue(model.canSend)
        try await restart()
        try await wait(for: "the relay") { self.model.relay.status == .online }
        try await Task.sleep(for: .seconds(2))
        XCTAssertEqual(model.people?.needsCheck, false)
        XCTAssertEqual(model.people?.people.map(\.name), ["Sam"])
    }

    func testDeletingTheIdentityAlsoDeletesTheQuestion() async throws {
        try await recoverWithPeople()
        try await model.erase()
        XCTAssertNil(model.people)
        _ = try await model.vault.create(named: "Mac", confirmed: LAContext())
        await model.load()
        XCTAssertEqual(model.people?.needsCheck, false)
        XCTAssertEqual(model.people?.people.isEmpty, true)
    }

    func testOldKeysAreKeptUntilTheRelayWasAsked() async throws {
        let keychain = Keychain(service: "us.hauken.bound-\(profile!)".lowercased())
        let sender = try XCTUnwrap(identity.devices().first { !$0.isThisDevice }).id.map { String(format: "%02x", $0) }.joined()
        let (old, new) = ("prekeys-\(sender)-1-fallback-old", "prekeys-\(sender)-2-fallback-new")
        func leaveOldKeys() throws { for name in [old, new] { try keychain.save(Data("old".utf8), as: name) } }

        // Without a relay, nothing can still be on its way.
        try leaveOldKeys()
        try await restart()
        XCTAssertFalse(try keychain.has(old))

        try await useOwnRelay()
        if try keychain.has(new) { try keychain.delete(new) }
        try leaveOldKeys()
        try await restart()
        try await wait(for: "the relay") { self.model.relay.status == .online }
        await model.files.refresh()
        XCTAssertTrue(try keychain.has(old), "a file that waits at the relay may need it")
    }

    func testWhatTheOwnersRelayCannotDo() async throws {
        try await useOwnRelay()
        let connection = try XCTUnwrap(model.relay.connection)
        model.relay.carryOut([.peopleOff], for: connection)
        XCTAssertEqual(model.relay.people, .turnedOff)
        try await take("120-people-off", AnyView(NavigationStack { RelayView() }))
    }

    /// A relay sends whoever asks to another address. Nobody goes there.
    func testRedirectsAreNotFollowed() async throws {
        let other = try OneAnswer("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
        let relay = try OneAnswer("HTTP/1.1 307 Temporary Redirect\r\nLocation: \(other.address)/v2\r\nSet-Cookie: a=b\r\nContent-Length: 0\r\n\r\n")
        defer { for server in [relay, other] { server.stop() } }
        setenv("BOUND_TEST_THEIR_RELAY", relay.address, 1)
        let url = "https://theirs.example/v2/drops/1"
        let request = RelayRequest(number: 1, method: "GET", url: url, proof: "proof", body: Data(), waits: 0, header: "Bound-Drop")
        for _ in 0..<2 {
            let answer = try await RelayWeb.shared.send(request)
            XCTAssertEqual(answer.status, 307)
        }
        let part = try write(1000, as: "part")
        let upload = RelayUpload(number: 2, part: 0, bytes: 1000, url: url, proof: "proof", path: part.path)
        let answer = try await RelayWeb.shared.send(upload) { _ in }
        XCTAssertEqual(answer.status, 307)
        XCTAssertTrue(other.asked.isEmpty)
        XCTAssertGreaterThanOrEqual(relay.asked.count, 3)
        XCTAssertTrue(relay.asked[0].contains("Bound-Drop: proof"))
        XCTAssertFalse(relay.asked.joined().contains("Bound-Request"))
        XCTAssertFalse(relay.asked.joined().localizedCaseInsensitiveContains("cookie"))
    }

    /// The relay is offline at first, and Bound is closed before it's back.
    func testDeleteTheIdentity() async throws {
        let place = try XCTUnwrap(ProcessInfo.processInfo.environment["BOUND_TEST_RELAY"])
        defer { setenv("BOUND_TEST_RELAY", place, 1) }
        try await useOwnRelay()
        try await meetSam()
        phone.goAway()
        try await send(write(1000, as: "Lease.pdf"))
        let kept = FolderInbox.usual.appending(path: "Kept.txt")
        try FileManager.default.createDirectory(at: FolderInbox.usual, withIntermediateDirectories: true)
        try Data("kept".utf8).write(to: kept)
        try FileManager.default.createDirectory(at: ownFolder("before-1"), withIntermediateDirectories: true)
        FolderInbox.settings.set(true, forKey: FolderInbox.Setting.savesAutomatically)
        FolderInbox.settings.set(3600, forKey: Lifetime.setting)
        try DebugLog.start()
        try await capture("150", [("delete", AnyView(NavigationStack { DeleteIdentityView(identity: identity) }), CGSize(width: 640, height: 560))])

        setenv("BOUND_TEST_RELAY", "http://localhost:1", 1)
        try await model.deleteIdentity(confirmed: LAContext())
        let left = AppModel.Deletion.stopped([.init(name: "relay.example", why: .offline)])
        XCTAssertEqual(model.deletion, left)
        try await capture("151", [("not-deleted", AnyView(DeletionView(deletion: left)), CGSize(width: 640, height: 560))])
        try await restart()
        XCTAssertEqual(model.deletion, .stopped([]))
        XCTAssertNil(model.relay.address, "it isn't used until this is settled")

        setenv("BOUND_TEST_RELAY", place, 1)
        try await model.deleteIdentity(confirmed: LAContext())
        guard case .new = model.stage else { return XCTFail("still set up") }
        try await expectNothingLeft()
        XCTAssertTrue(FileManager.default.fileExists(atPath: kept.path))

        // Her phone says so, and doesn't bring her back.
        try phone.useRelays()
        try await wait(for: "the phone to hear") { self.phone.isForgotten }
        _ = try await model.vault.create(named: "My Mac", confirmed: LAContext())
        await model.load()
        XCTAssertEqual(identity.devices().count, 1)
        XCTAssertNil(model.deletion)
        XCTAssertTrue(model.files.all.isEmpty && model.people?.people.isEmpty == true)
    }

    /// Bound was stopped while it deleted what's on this Mac.
    func testGoOnDeletingAfterACrash() async throws {
        FolderInbox.settings.set(3600, forKey: Lifetime.setting)
        await model.moved(toBackground: true)
        // Otherwise it would still use the keychain, which Bound after a crash can't.
        try await Task.sleep(for: .seconds(1))
        DeletionMark.now = .erasing
        model = AppModel(makeLink: network.makeLink, makePairingLink: table.makeLink)
        await model.load()
        guard case .new = model.stage else { return XCTFail("still set up") }
        try await expectNothingLeft()
    }

    func testSettingUpAgainKeepsNoData() async throws {
        try FileManager.default.createDirectory(at: ownFolder("before-1"), withIntermediateDirectories: true)
        await model.moved(toBackground: true)
        try await model.vault.leave()
        XCTAssertEqual(try ownFolders(), [])
    }

    private func expectNothingLeft() async throws {
        let opened = try await Vault(inbox: deviceInbox).open()
        XCTAssertNil(opened)
        XCTAssertEqual(try Keychain(service: "us.hauken.bound-\(profile!)".lowercased()).names(), [])
        XCTAssertEqual(try ownFolders(), [])
        let settings = FolderInbox.settings.persistentDomain(forName: "us.hauken.bound.\(profile!)") ?? [:]
        XCTAssertEqual(settings.keys.sorted(), [])
        XCTAssertNil(UserDefaults.standard.object(forKey: "seenDevices-\(profile!)"))
        XCTAssertNil(DebugLog.file)
    }

    private func ownFolder(_ end: String) -> URL { .applicationSupportDirectory.appending(path: "Bound-\(profile!)-\(end)") }
    private func ownFolders() throws -> [String] {
        try FileManager.default.contentsOfDirectory(atPath: URL.applicationSupportDirectory.path).filter { $0.hasPrefix("Bound-\(profile!)") }
    }

    // MARK: - What the tests have in common

    private func code(_ whose: String) throws -> String {
        let codes = try XCTUnwrap(ProcessInfo.processInfo.environment["\(whose)_RELAY_CODES"]).split(separator: "|")
        defer { Self.used[whose, default: 0] += 1 }
        return String(codes[Self.used[whose, default: 0]])
    }

    /// When the Mac tells each relay that the owner left.
    private var farewells: [Date] { Array(model.vault.farewells().values) }

    private func useOwnRelay() async throws {
        try await phone.useRelay(code("PEOPLE"))
        try await wait(for: "the news of the relay") { self.model.relay.status == .online }
    }

    /// Sam has a relay, and then Ana adds him. His relay hears of her before he does anything else.
    private func meetSam() async throws {
        let named = await model.setOwnName("Ana")
        XCTAssertTrue(named)
        sam = try OtherDevice(person: "Sam", makePairingLink: table.makeLink)
        try await sam.useRelay(code("THEIR"))
        samID = try await add(sam).id
        try sam.useRelays()
        try await wait(for: "Sam's relay") { self.sam.isOnline }
        try await Task.sleep(for: .seconds(1))
    }

    /// Sam sends until he has keys for both of Ana's devices, as each leaves its own at her relay.
    private func meetSamWithTwoDevices() async throws {
        try await useOwnRelay()
        try await meetSam()
        try phone.useRelays()
        let hello = try write(10, as: "Hello.txt")
        for _ in 0..<20 where phone.files.isEmpty {
            _ = try sam.send(hello, to: identity.id(), mediaType: "text/plain")
            try await wait(for: "the relay to have it") { self.sam.files.allSatisfy { $0.relayCopy == .everything } }
            try await Task.sleep(for: .seconds(1))
        }
        XCTAssertFalse(phone.files.isEmpty)
        try await wait(for: "the Mac to ask") { self.model.files.waiting.count == self.sam.files.count }
        for file in model.files.waiting { await model.files.decline(file) }
        try await wait(for: "nothing to wait") { self.model.files.waiting.isEmpty && !self.phone.files.contains { $0.status == .waiting } }
    }

    private func send(_ file: URL) async throws {
        guard case .sent = await model.files.send(try await PickedFile.chosen(file), to: .person(person), for: 3600) else {
            return XCTFail(model.files.problem?.title ?? "Not sent")
        }
    }

    private var files: AnyView { AnyView(NavigationStack { FilesView(identity: identity) }) }
    private func fileScreen(_ name: String) -> AnyView { AnyView(NavigationStack { FileView(id: sent(name).key, identity: identity) }) }
    private func take(_ name: String, _ view: AnyView) async throws { try await capture(name, [("people", view, CGSize(width: 640, height: 560))]) }
    private func sent(_ name: String) -> TransferInfo { model.files.all.first { $0.isSending && $0.name == name }! }
    private func received(_ name: String) -> TransferInfo { model.files.all.first { !$0.isSending && $0.name == name }! }
}

/// A server that gives everybody the same answer.
private final class OneAnswer: @unchecked Sendable {
    private let listener: NWListener
    private let queue = DispatchQueue(label: "one answer")
    private var heard: [String] = []
    var asked: [String] { queue.sync { heard } }
    var address: String { "http://localhost:\(listener.port!.rawValue)" }

    init(_ answer: String) throws {
        listener = try NWListener(using: .tcp, on: .any)
        let ready = DispatchSemaphore(value: 0)
        listener.stateUpdateHandler = { if case .ready = $0 { ready.signal() } }
        listener.newConnectionHandler = { [weak self, queue] connection in
            connection.start(queue: queue)
            connection.receive(minimumIncompleteLength: 1, maximumLength: 1 << 16) { [weak self] data, _, _, _ in
                self?.heard.append(String(decoding: data ?? Data(), as: UTF8.self))
                connection.send(content: Data(answer.utf8), contentContext: .finalMessage, isComplete: true, completion: .contentProcessed { _ in })
            }
        }
        listener.start(queue: queue)
        ready.wait()
    }

    func stop() { listener.cancel() }
}
