import SwiftUI
import UserNotifications
import XCTest
@testable import Bound

/// Finds a person nearby, and sends them files and gets some, with everything the app has except its network.
final class PeopleNearbyTests: TwoDevicesTestCase {
    private var sam: OtherDevice!
    private var samID: Data!
    private var identity: Identity {
        guard case .ready(let identity) = model.stage else { preconditionFailure() }
        return identity
    }
    private var person: PersonInfo { model.people!.people.first { $0.id == samID }! }
    private var seesSam: Bool { model.nearby.people == [samID] }
    private var isSeenBySam: Bool { !sam.peopleNearby.isEmpty }

    override func setUp() async throws {
        try await super.setUp()
        try await wait(for: "the other device") { !self.model.nearby.devices.isEmpty }
        FolderInbox.settings.set(true, forKey: FolderInbox.Setting.isChosen)
        (samID, sam) = try await addSam()
        try await wait(for: "the phone to have them") { self.phone.people?.people.count == 1 }
    }

    override func tearDown() async throws {
        sam?.stop()
        try await super.tearDown()
    }

    func testPeopleSeeEachOtherUntilOneIsRemoved() async throws {
        XCTAssertFalse(seesSam)
        try sam.meetOthers(makeLink: network.makeLink)
        try await wait(for: "each to see the other") { self.seesSam && self.isSeenBySam }
        XCTAssertEqual(sam.peopleNearby, [identity.id()])
        XCTAssertFalse(sam.isNearAnother, "Ana's devices aren't Sam's")
        XCTAssertEqual(model.nearby.devices.count, 1)
        try await take("92-nearby", list)
        try await take("93-person", screen(.person(samID)))

        // It settles, and nobody takes new names all the time.
        try await Task.sleep(for: .seconds(2))
        let names = network.advertised.count
        await model.load()
        try await Task.sleep(for: .seconds(2))
        XCTAssertEqual(network.advertised.count, names)

        let removed = await model.remove(person)
        XCTAssertTrue(removed)
        let gone = ContinuousClock.now
        try await wait(for: "the connections to close") { self.model.nearby.people.isEmpty }
        XCTAssertLessThan(.now - gone, .seconds(1))
        // Sam hasn't heard of it, and still looks.
        try await wait(for: "Sam to see nobody") { !self.isSeenBySam }
        XCTAssertEqual(sam.people?.people.count, 1)
        try await Task.sleep(for: .seconds(6))
        XCTAssertFalse(isSeenBySam)
        XCTAssertFalse(seesSam)
        XCTAssertEqual(model.nearby.devices.count, 1)
    }

    /// Two people with a device each.
    /// It leaves at many moments, so also right before the Mac knows who it is.
    func testADeviceThatLeavesWhileItConnectsIsGone() async throws {
        network.delay = .milliseconds(50)
        for moment in 0..<16 {
            phone.goAway()
            // Whatever is still on its way arrives.
            try await Task.sleep(for: .milliseconds(200))
            try await wait(for: "the phone to leave, \(moment)", seconds: 3) { self.model.nearby.devices.isEmpty }
            try phone.meetOthers(makeLink: network.makeLink)
            try await Task.sleep(for: .milliseconds(300 + 15 * moment))
        }
        try await wait(for: "the phone") { !self.model.nearby.devices.isEmpty }
    }

    func testPeopleSeeEachOtherWithinTwoSeconds() async throws {
        phone.goAway()
        try await wait(for: "the phone to leave") { self.model.nearby.devices.isEmpty }
        var times: [Duration] = []
        for _ in 0..<20 {
            let start = ContinuousClock.now
            try sam.meetOthers(makeLink: network.makeLink)
            try await wait(for: "each to see the other") { self.seesSam && self.isSeenBySam }
            times.append(.now - start)
            sam.goAway()
            try await wait(for: "Sam to leave") { !self.seesSam }
        }
        XCTAssertGreaterThanOrEqual(times.count { $0 < .seconds(2) }, 19, "\(times)")
        print("Seen after \(times.sorted())")
    }

    /// An airport, with an office of friends in it.
    func testACrowd() async throws {
        var random = SystemRandomNumberGenerator()
        func bytes(_ count: Int) -> Data { Data((0..<count).map { _ in random.next() as UInt8 }) }
        for _ in 0..<500 { network.strangers[bytes(24).map { String(format: "%02x", $0) }.joined()] = (0..<4).map { _ in bytes(240) } }
        try sam.meetOthers(makeLink: network.makeLink)
        try await wait(for: "each to see the other") { self.seesSam && self.isSeenBySam }

        var friends: [OtherDevice] = []
        defer { friends.forEach { $0.stop() } }
        for _ in 0..<11 {
            let friend = try OtherDevice(person: "Friend", makePairingLink: table.makeLink)
            friends.append(friend)
            try await add(friend)
        }
        phone.goAway()
        // All strangers take new names while the friends arrive.
        let clock = ContinuousClock(), start = clock.now
        var longest = Duration.zero
        let watch = Task {
            while !Task.isCancelled {
                let before = clock.now
                try await Task.sleep(for: .milliseconds(20))
                longest = max(longest, clock.now - before)
            }
        }
        for name in Array(network.strangers.keys) {
            network.strangers[name] = nil
            network.strangers[bytes(24).map { String(format: "%02x", $0) }.joined()] = (0..<4).map { _ in bytes(240) }
            await Task.yield()
        }
        let made = network.made
        for friend in friends { try friend.meetOthers(makeLink: network.makeLink) }
        try await wait(for: "all to be seen") { self.model.nearby.people.count == 12 }
        print("Seen after \(clock.now - start), \(network.made - made) connections, held up for \(longest) at most")
        XCTAssertLessThan(longest, .seconds(1))

        // A file doesn't wait for its turn.
        let last = friends.last!, id = last.ownerID, file = try write(1000, as: "Gate.pdf")
        guard case .sent = await model.files.send(try await PickedFile.chosen(file), to: .person(model.people!.people.first { $0.id == id }!), for: 3600) else {
            return XCTFail("Not sent")
        }
        try await wait(for: "the offer", seconds: 3) { last.files.first?.status == .waiting }
        try last.accept(last.files[0])
        try await wait(for: "delivery") { self.sent("Gate.pdf").status == .delivered }
        watch.cancel()
    }

    /// Everybody has so many people that the right tag isn't always there.
    func testSomebodyWhoseRecordsTakeTurns() async throws {
        phone.goAway()
        network.showsOthers = true
        try sam.meetOthers(makeLink: network.makeLink)
        try await Task.sleep(for: .seconds(4))
        XCTAssertFalse(seesSam)
        network.showsOthers = false
        try await wait(for: "each to see the other") { self.seesSam && self.isSeenBySam }

        let made = network.made
        for _ in 0..<3 {
            network.showsOthers = true
            try await Task.sleep(for: .seconds(1))
            XCTAssertTrue(seesSam)
            // Looks at everybody anew.
            await model.load()
            XCTAssertTrue(seesSam)
        }
        XCTAssertEqual(network.made, made)
        let removed = await model.remove(person)
        XCTAssertTrue(removed)
        try await wait(for: "Sam to be gone") { self.model.nearby.people.isEmpty }
    }

    func testRecordsTakeTurns() {
        let records = (0..<3).map { [Data([$0])] }, start = ContinuousClock.now
        var turns = Turns(records, now: start)
        XCTAssertEqual(turns.current, records[0])
        XCTAssertNil(turns.next(now: start + .seconds(4)))
        XCTAssertEqual((1...4).map { turns.next(now: start + .seconds(5 * $0)) }, [records[1], records[2], records[0], records[1]])
        var one = Turns([records[0]], now: start)
        XCTAssertNil(one.next(now: start + .seconds(60)))
    }

    func testNotBeingSeenIsForOneDevice() async throws {
        try sam.meetOthers(makeLink: network.makeLink)
        try await wait(for: "each to see the other") { self.seesSam && self.isSeenBySam }
        FolderInbox.settings.set(false, forKey: ShownToPeople.setting)
        await model.load()
        XCTAssertFalse(seesSam)
        try await Task.sleep(for: .seconds(6))
        XCTAssertFalse(seesSam)
        XCTAssertTrue(isSeenBySam, "The phone has a setting of its own")
        XCTAssertEqual(model.nearby.devices.count, 1, "The owner's devices still see each other")
        let hidden = AnyView(NavigationStack { SettingsView() })
        try await capture("94", [("hidden", hidden, CGSize(width: 640, height: 900))])

        phone.isShown = false
        try await wait(for: "Sam to see nobody") { !self.isSeenBySam }
        try await wait(for: "the phone") { self.model.nearby.devices.count == 1 && self.phone.isNearAnother }
        // Nothing gives away the setting, or how many people there are.
        XCTAssertEqual(Set(network.advertised.map { $0.tags.map(\.count) }), [[240]])

        FolderInbox.settings.removeObject(forKey: ShownToPeople.setting)
        await model.load()
        try await wait(for: "each to see the other") { self.seesSam && self.isSeenBySam }
    }

    func testSendToAPerson() async throws {
        try sam.meetOthers(makeLink: network.makeLink)
        try await wait(for: "each to see the other") { self.seesSam && self.isSeenBySam }
        var posted: [UNNotificationRequest] = []
        let notices = Notices(files: model.files, open: {}, isWindowOpen: { false }, post: { posted.append($0) })
        model.files.refreshed = { notices.update(name: self.model.name) }
        await model.files.refresh()

        let toSend = ToSend(model: model) {}
        let lease = try write(3_000_000, as: "Lease.pdf"), notes = try write(10, as: "Notes.txt")
        await toSend.add([lease, notes], for: .person(person))
        let picked = try XCTUnwrap(toSend.picked.first)
        try await capture("95", [
            ("send-to", AnyView(SendView(files: picked.files, identity: identity, first: picked.receiver) {}), CGSize(width: 480, height: 560))
        ])
        for file in picked.files {
            guard case .sent(let sent) = await model.files.send(file, to: .person(person), for: 3600) else { return XCTFail("Not sent") }
            XCTAssertEqual(sent.person, samID)
        }
        try await wait(for: "both offers") { self.sam.files.count { $0.status == .waiting } == 2 }
        XCTAssertEqual(model.status(of: sent("Lease.pdf")), "Sending")
        XCTAssertNil(sam.content(of: "Lease.pdf"))
        // The phone has nothing to do with it.
        XCTAssertTrue(phone.files.isEmpty)

        try sam.accept(sam.files.first { $0.name == "Lease.pdf" }!)
        try sam.decline(sam.files.first { $0.name == "Notes.txt" }!)
        try await wait(for: "both answers") { self.sent("Lease.pdf").status == .delivered && self.sent("Notes.txt").status == .declined }
        XCTAssertEqual(sam.content(of: "Lease.pdf"), try Data(contentsOf: lease))
        XCTAssertEqual(Set(posted.map(\.content.title)), ["Delivered to Sam", "Declined by Sam"])
        try await take("96-files", AnyView(NavigationStack { FilesView(identity: identity) }))
        try await take("97-delivered", fileScreen("Lease.pdf"))
        try await take("98-person-files", screen(.files(samID)))
        try await take("99-person", screen(.person(samID)))
    }

    func testAFileWaitsUntilThePersonIsNear() async throws {
        let video = folder.appending(path: "Holiday.mov")
        try Data(count: 100_000_000).write(to: video)
        guard case .sent = await model.files.send(try await PickedFile.chosen(video), to: .person(person), for: 3600) else { return XCTFail("Not sent") }
        XCTAssertEqual(model.status(of: sent("Holiday.mov")), "Not sent, Sam not nearby")
        try await take("100-not-near", fileScreen("Holiday.mov"))

        try sam.meetOthers(makeLink: network.makeLink)
        try await wait(for: "the offer") { self.sam.files.first?.status == .waiting }
        try sam.accept(sam.files[0])
        try await wait(for: "some of it") { self.moved > 10_000_000 }
        network.breakAll()
        let before = moved
        try await wait(for: "the file to go on") { self.moved > before + 10_000_000 || self.sent("Holiday.mov").status == .delivered }
        try await wait(for: "delivery") { self.sent("Holiday.mov").status == .delivered }
        XCTAssertEqual(sam.content(of: "Holiday.mov"), try Data(contentsOf: video))
    }

    /// Also with "Save automatically", which is for the owner's own devices.
    func testAPersonsFileAlwaysAsks() async throws {
        FolderInbox.settings.set(true, forKey: FolderInbox.Setting.savesAutomatically)
        phone.isShown = false
        try sam.meetOthers(makeLink: network.makeLink)
        try await wait(for: "each to see the other") { self.seesSam && self.isSeenBySam }
        var posted: [UNNotificationRequest] = []
        let notices = Notices(files: model.files, open: {}, isWindowOpen: { false }, post: { posted.append($0) })
        model.files.refreshed = { notices.update(name: self.model.name) }
        await model.files.refresh()

        let photo = try write(3_000_000, as: "Photo.heic")
        let picture = try XCTUnwrap(NSImage(systemSymbolName: "sun.max", accessibilityDescription: nil)?.tiffRepresentation.flatMap(NSBitmapImageRep.init)?
            .representation(using: .jpeg, properties: [:]))
        _ = try sam.send(photo, to: identity.id(), mediaType: "image/heic", thumbnail: picture)
        try await wait(for: "the question") { self.model.files.waiting.count == 1 }
        try await Task.sleep(for: .seconds(1))
        let file = model.files.waiting[0]
        XCTAssertEqual([file.status == .waiting, exists("Photo.heic")], [true, false], "Saved without asking")
        XCTAssertNil(file.thumbnail)
        XCTAssertNotNil(file.coveredPreview)
        XCTAssertEqual(model.name(of: file), "Sam")
        XCTAssertEqual(posted.map(\.content.title), ["From Sam"])
        try await take("101-waiting", AnyView(NavigationStack { FilesView(identity: identity) }))
        try await capture("102", [("menu", AnyView(MenuView(model: model)), CGSize(width: 360, height: 300))])

        await model.files.accept(file)
        try await wait(for: "delivery") { self.sam.files.first?.status == .delivered }
        XCTAssertEqual(try Data(contentsOf: saved("Photo.heic")), try Data(contentsOf: photo))
        try await wait(for: "the list") { self.model.files.all.first?.status == .delivered }
        XCTAssertEqual(posted.map(\.content.title), ["From Sam"], "The owner knows, as they chose it")

        // What isn't a picture has no preview to ask for.
        _ = try sam.send(write(1000, as: "Lease.pdf"), to: identity.id(), mediaType: "application/pdf", thumbnail: picture)
        try await wait(for: "the second question") { self.model.files.waiting.count == 1 }
        XCTAssertNil(model.files.waiting[0].coveredPreview)
        await model.files.decline(model.files.waiting[0])
        try await wait(for: "the answer") { self.sam.files.contains { $0.status == .declined } }
    }

    func testOnlyOneOfTheOwnersDevicesGetsIt() async throws {
        try sam.meetOthers(makeLink: network.makeLink)
        try await wait(for: "all to see each other") { self.seesSam && self.isSeenBySam && !self.phone.peopleNearby.isEmpty }
        _ = try sam.send(write(1_000_000, as: "Lease.pdf"), to: identity.id(), mediaType: "application/pdf")
        try await wait(for: "both to ask") { self.model.files.waiting.count == 1 && self.phone.files.first?.status == .waiting }
        try phone.accept(phone.files[0])
        try await wait(for: "the phone to have it") { self.phone.content(of: "Lease.pdf") != nil }
        try await wait(for: "the Mac to hear of it") { self.model.files.waiting.isEmpty }
        try await wait(for: "which device it was") { self.model.status(of: self.model.files.all[0]) == "Saved on My iPhone" }
        XCTAssertFalse(exists("Lease.pdf"))
        XCTAssertEqual(sam.files[0].status, .delivered)
    }

    func testRemovingSomebodyTakesTheirFilesAlong() async throws {
        try sam.meetOthers(makeLink: network.makeLink)
        try await wait(for: "each to see the other") { self.seesSam && self.isSeenBySam }
        for name in ["One.pdf", "Two.pdf"] { _ = try sam.send(write(1000, as: name), to: identity.id(), mediaType: "application/pdf") }
        try await wait(for: "the questions") { self.model.files.waiting.count == 2 }
        let removed = await model.remove(person)
        XCTAssertTrue(removed)
        XCTAssertTrue(model.files.all.isEmpty)
        XCTAssertFalse(exists("One.pdf"))
    }

    func testWhoCanBeChosen() async throws {
        let kim = try OtherDevice(person: "Kim", makePairingLink: table.makeLink)
        defer { kim.stop() }
        let kimID = try await add(kim).id
        XCTAssertEqual(Set(model.receivingPeople.map(\.id)), [samID, kimID])

        // Whoever something went to last comes first, but after those who are near.
        guard case .sent = await model.files.send(try await PickedFile.chosen(write(10, as: "Notes.txt")), to: .person(person), for: 3600) else {
            return XCTFail("Not sent")
        }
        XCTAssertEqual(model.receivingPeople.map(\.name), ["Sam", "Kim"])
        try kim.meetOthers(makeLink: network.makeLink)
        try await wait(for: "Kim") { self.model.nearby.people == [kimID] }
        XCTAssertEqual(model.receivingPeople.map(\.name), ["Kim", "Sam"])

        // A device that may not send offers nobody.
        let device = identity.devices().first(where: \.isThisDevice)!
        try phone.limit(device.id, DeviceRules(sends: false, receives: true, usesRelay: true))
        try await wait(for: "the limit") { !self.model.canSend }
        XCTAssertTrue(model.receivingPeople.isEmpty)
    }

    // MARK: - What the tests have in common

    private var list: AnyView { AnyView(DeviceNavigation { PeopleView(identity: identity) }) }
    private var moved: UInt64 { model.files.moved[sent("Holiday.mov").id] ?? 0 }
    private func screen(_ step: PeopleStep) -> AnyView { AnyView(NavigationStack { step.screen }) }
    private func fileScreen(_ name: String) -> AnyView { AnyView(NavigationStack { FileView(id: sent(name).key, identity: identity) }) }
    private func take(_ name: String, _ view: AnyView) async throws { try await capture(name, [("people", view, CGSize(width: 640, height: 560))]) }
    private func sent(_ name: String) -> TransferInfo { model.files.all.first { $0.isSending && $0.name == name }! }
}
