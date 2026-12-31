import SwiftUI
import XCTest
@testable import Bound

/// What the app says and does when something changes at a person's end. Sam has a phone, and gets a tablet.
final class PeopleChangesTests: TwoDevicesTestCase {
    private var sam: OtherDevice!
    private var tablet: OtherDevice!
    private var samID: Data!
    private var identity: Identity {
        guard case .ready(let identity) = model.stage else { preconditionFailure() }
        return identity
    }
    private var person: PersonInfo { model.people!.people.first { $0.id == samID }! }
    private var seesSam: Bool { model.nearby.people.contains(samID) }

    override func setUp() async throws {
        try await super.setUp()
        try await wait(for: "the other device") { !self.model.nearby.devices.isEmpty }
        FolderInbox.settings.set(true, forKey: FolderInbox.Setting.isChosen)
        (samID, sam) = try await addSam()
        tablet = try OtherDevice()
    }

    override func tearDown() async throws {
        sam?.stop()
        tablet?.stop()
        try await super.tearDown()
    }

    func testANewDeviceIsShownUntilThePersonIsOpened() async throws {
        XCTAssertNil(model.newDevice(of: person))
        try await sam.addDevice(tablet, named: "Tablet")
        try sam.meetOthers(makeLink: network.makeLink)
        try await wait(for: "the news") { self.person.devices == 2 }
        let new = try XCTUnwrap(model.newDevice(of: person))
        XCTAssertEqual(new.kind, .added)
        XCTAssertLessThan(abs(Double(new.time) - Date.now.timeIntervalSince1970), 60)
        try await take("130-new-device", list)
        try await take("131-person", screen(.person(samID)))

        // It's still news after a restart, until the owner has seen it.
        try await restart()
        XCTAssertEqual(model.newDevice(of: person), new)
        model.sawChanges(of: person)
        XCTAssertNil(model.newDevice(of: person))
        try await restart()
        XCTAssertNil(model.newDevice(of: person))
        XCTAssertEqual(person.changes, [new], "the date stays")
    }

    func testANewNameWaitsForTheOwner() async throws {
        try sam.meetOthers(makeLink: network.makeLink)
        try await wait(for: "them to see each other") { self.seesSam }
        try rename("Samuel")
        try await wait(for: "the new name") { self.person.newName == "Samuel" }
        XCTAssertEqual(person.name, "Sam")
        try await take("132-new-name", list)
        try await take("133-person", screen(.person(samID)))
        await model.useNewName(of: person)
        XCTAssertEqual([person.name, person.newName], ["Samuel", nil])

        // The owner's own name for him stays.
        let isRenamed = await model.rename(person, to: "Sammy")
        XCTAssertTrue(isRenamed)
        try rename("Mallory")
        try await wait(for: "the next name") { self.person.newName == "Mallory" }
        XCTAssertEqual(person.name, "Sammy")
    }

    func testTwoHistoriesPauseOnlyThatPerson() async throws {
        let kim = try OtherDevice(person: "Kim", makePairingLink: table.makeLink)
        defer { kim.stop() }
        try await add(kim)
        let kims = model.people!.people.first { $0.name == "Kim" }!
        try await haveSamsDevicesChangeApart()
        let before = try await send("Before.pdf", to: person)
        XCTAssertEqual(before, "Not sent, Sam not nearby")

        try tablet.meetOthers(makeLink: network.makeLink)
        try await wait(for: "the second history") { self.person.status == .changedTwice }
        XCTAssertEqual(model.status(of: file("Before.pdf")), "Not sent, sending paused")
        XCTAssertEqual(person.whyPaused, "Sending paused, their devices changed twice")
        guard case .failed = await model.files.send(try await picked("No.pdf"), to: .person(person), for: 3600) else { return XCTFail("It was sent") }
        XCTAssertEqual(model.files.problem?.title, "Not sent, sending to Sam paused")
        model.files.problem = nil
        try await take("134-paused", list)
        try await take("135-person", screen(.person(samID)))
        try await take("136-file", AnyView(NavigationStack { FileView(id: file("Before.pdf").key, identity: identity) }))
        let sheet = try await picked("Send.pdf")
        try await take("137-send-to", AnyView(SendView(files: [sheet], identity: identity) {}))
        sheet.discard()

        // Everybody else still gets files.
        try kim.meetOthers(makeLink: network.makeLink)
        _ = try await send("Yes.pdf", to: kims)
        try await wait(for: "Kim to be asked") { kim.files.first?.status == .waiting }

        // Nobody has to do anything here once Sam has settled it.
        try sam.meetOthers(makeLink: network.makeLink)
        try await wait(for: "Sam's devices to find out") { self.sam.isInConflict && self.tablet.isInConflict }
        XCTAssertEqual(person.status, .changedTwice)
        try sam.settle(with: sam.words)
        try await wait(for: "the end", seconds: 90) { self.person.status == .ready }
        try await wait(for: "the file") { self.sam.files.contains { $0.name == "Before.pdf" && $0.status == .waiting } }
        XCTAssertNil(person.whyPaused)
    }

    func testTwoHistoriesWithTheRecoveryKeyNeedAddingAgain() async throws {
        try await haveSamsDevicesChangeApart()
        // The two meet where Ana isn't.
        let elsewhere = MemoryNetwork()
        for device in [sam!, tablet!] { try device.meetOthers(makeLink: elsewhere.makeLink) }
        try await wait(for: "both to find out") { self.sam.isInConflict && self.tablet.isInConflict }
        for device in [sam!, tablet!] {
            device.goAway()
            try device.settle(with: sam.words)
        }
        for device in [sam!, tablet!] {
            try device.meetOthers(makeLink: network.makeLink)
            try await Task.sleep(for: .seconds(3))
            device.goAway()
        }
        try await wait(for: "both histories") { self.person.status == .changedForGood }
        XCTAssertEqual(person.whyPaused, "Sending paused, add each other again")
        try await take("138-for-good", screen(.person(samID)))

        let isRemoved = await model.remove(person)
        XCTAssertTrue(isRemoved)
        // An own device that hasn't heard of it yet would bring both histories back.
        try await wait(for: "her phone to hear") { self.phone.people?.people.isEmpty == true }
        phone.goAway()
        try await wait(for: "the phone to leave") { self.model.nearby.devices.isEmpty }
        try await add(sam)
        XCTAssertEqual(person.status, .ready)
    }

    func testTwoPeopleWithOneNameHaveTheirDates() async throws {
        XCTAssertNil(model.whenAdded(person))
        let new = try OtherDevice(person: "Sam", makePairingLink: table.makeLink)
        defer { new.stop() }
        let added = try await add(new)
        XCTAssertEqual(added.sameName, [samID])
        for person in model.people!.people { XCTAssertEqual(model.whenAdded(person), "Added \(shownDate(person.added))") }
        try await take("139-same-name", list)
        let sheet = try await picked("Send.pdf")
        try await take("140-send-to", AnyView(SendView(files: [sheet], identity: identity) {}))
        sheet.discard()
        let isRemoved = await model.remove(person)
        XCTAssertTrue(isRemoved)
        XCTAssertNil(model.whenAdded(model.people!.people[0]))
    }

    func testAnOwnDeviceWithAnOlderVersion() async throws {
        let other = identity.devices().first { !$0.isThisDevice }!
        XCTAssertEqual(model.nearby.tooOldForPeople, [])
        phone.goAway()
        try await wait(for: "the phone to leave") { self.model.nearby.devices.isEmpty }
        // No older version runs here, so this stands for having met one.
        model.nearby.note(other.id, isTooOldForPeople: true)
        try await take("141-older", AnyView(NavigationStack { DeviceView(device: other) }))
        XCTAssertEqual(model.nearby.tooOldForPeople, [other.id])
        // It has been updated.
        try phone.meetOthers(makeLink: network.makeLink)
        try await wait(for: "the phone") { !self.model.nearby.devices.isEmpty }
        XCTAssertEqual(model.nearby.tooOldForPeople, [])
    }

    // MARK: - What the tests have in common

    /// Each of the two changes the list without the other. Ana has only heard of the first by the end.
    private func haveSamsDevicesChangeApart() async throws {
        try await sam.addDevice(tablet, named: "Tablet")
        for device in [sam!, tablet!] { try device.meetOthers(makeLink: network.makeLink) }
        try await wait(for: "both to know Ana") { self.person.devices == 2 && self.tablet.people?.people.count == 1 && !self.tablet.peopleNearby.isEmpty }
        for device in [sam!, tablet!] { device.goAway() }
        try await wait(for: "them to leave") { !self.seesSam }
        for device in [sam!, tablet!] { try device.changeApart() }
        let before = person.lastContact ?? 0
        try await Task.sleep(for: .seconds(1.1))
        try sam.meetOthers(makeLink: network.makeLink)
        try await wait(for: "his phone") { self.seesSam && self.person.lastContact ?? 0 > before }
        sam.goAway()
        try await wait(for: "it to leave") { !self.seesSam }
        XCTAssertEqual(person.status, .ready)
    }

    private func rename(_ name: String) throws {
        try sam.call(themselves: name)
        sam.goAway()
        try sam.meetOthers(makeLink: network.makeLink)
    }

    private func picked(_ name: String) async throws -> PickedFile { try await .chosen(write(1000, as: name)) }

    /// Returns what the owner sees then.
    private func send(_ name: String, to person: PersonInfo) async throws -> String {
        guard case .sent = await model.files.send(try await picked(name), to: .person(person), for: 3600) else {
            XCTFail(model.files.problem?.title ?? "Not sent")
            return ""
        }
        return model.status(of: file(name))
    }

    private func file(_ name: String) -> TransferInfo { model.files.all.first { $0.name == name }! }
    private var list: AnyView { AnyView(DeviceNavigation { PeopleView(identity: identity) }) }
    private func screen(_ step: PeopleStep) -> AnyView { AnyView(NavigationStack { step.screen }) }
    private func take(_ name: String, _ view: AnyView) async throws { try await capture(name, [("people", view, CGSize(width: 640, height: 560))]) }
}
