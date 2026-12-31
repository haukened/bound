import LocalAuthentication
import SwiftUI
import XCTest
@testable import Bound

/// Adds people with everything the app has, except its network and Touch ID.
final class PeopleTests: TwoDevicesTestCase {
    private var sheet: CGSize { CGSize(width: 640, height: 560) }
    private var identity: Identity {
        guard case .ready(let identity) = model.stage else { preconditionFailure() }
        return identity
    }
    private var names: [String] { model.people?.people.map(\.name) ?? [] }
    private var pairing: PairingModel { model.pairing! }

    override func setUp() async throws {
        try await super.setUp()
        try await wait(for: "the other device") { !self.model.nearby.devices.isEmpty }
    }

    func testAddingStartsWithTheOwnersNameThenACode() async throws {
        let sam = try OtherDevice(person: "Sam", makePairingLink: table.makeLink)
        defer { sam.stop() }
        try await take("70-none", list)
        model.addPerson()
        XCTAssertTrue(model.asksOwnName)
        XCTAssertNil(model.pairing)
        try await take("71-own-name", AnyView(OwnNameView(isFirst: true)))
        let isNamed = await model.setOwnName("Ana")
        XCTAssertTrue(isNamed)
        XCTAssertFalse(model.asksOwnName)

        // A computer shows its code.
        try await wait(for: "the code") { self.pairing.code != nil }
        XCTAssertEqual(pairing.entry, .showCode)
        XCTAssertTrue(pairing.code!.text.hasPrefix("BOUND1P:"))
        try await take("72-code", adding)
        try sam.scan(pairing.code!.text)
        try await wait(for: "the question") { self.pairing.stage == .askToAddPerson(name: "Sam", isKnown: false) }
        try await wait(for: "the other question") { sam.askedAbout == "Ana" }
        try await take("73-ask", adding)
        model.stopPairing()
        try await wait(for: "the other to hear it") { sam.ending == .declined }
        await model.load()
        XCTAssertEqual(names, [])
        XCTAssertEqual(sam.people?.people, [])
        let settings = AnyView(NavigationStack { SettingsView() })
        try await take("74-settings", settings)
    }

    func testAnOwnDeviceIsNoPerson() async throws {
        try await startAdding(.showDigits)
        // The phone has heard the owner's name, and is asked to add a person.
        try await wait(for: "the name") { self.phone.people?.ownName == "Ana" }
        let digits = try phone.showDigitsToPerson()
        pairing.start(.type)
        pairing.typed(digits)
        try await wait(for: "the end") { self.pairing.stage == .ended(.yourself) }
        try await take("75-yourself", adding)
    }

    func testACodeThatIsUsedTwiceWarnsEverybody() async throws {
        let sam = try OtherDevice(person: "Sam", makePairingLink: table.makeLink), thief = try OtherDevice(person: "Eve", makePairingLink: table.makeLink)
        defer { sam.stop(); thief.stop() }
        try await startAdding(.showCode)
        let text = pairing.code!.text
        sam.answer = .wait
        try sam.scan(text)
        try await wait(for: "the question") { self.pairing.stage == .askToAddPerson(name: "Sam", isKnown: false) }
        try thief.scan(text)
        try await wait(for: "the warning") { self.pairing.stage == .warning(.codeUsedTwice) }
        try await wait(for: "the others' warnings") { sam.ending == .codeUsedTwice && thief.ending == .codeUsedTwice }
        try await take("76-used-twice", adding)

        // The only way on makes a new code.
        pairing.start(pairing.entry)
        try await wait(for: "a new code") { self.pairing.code != nil }
        XCTAssertNotEqual(pairing.code?.text, text)
        XCTAssertEqual(names, [])
    }

    func testCodesForDevicesAndPeopleAreNeverMixed() async throws {
        let sam = try OtherDevice(person: "Sam", makePairingLink: table.makeLink)
        defer { sam.stop() }
        try await startAdding(.scan)
        XCTAssertFalse(pairing.scanned("https://example.com"))
        let forDevice = try sam.codeForDevice()
        XCTAssertTrue(pairing.scanned(forDevice))
        XCTAssertEqual(pairing.stage, .warning(.codeForDevice))
        try await take("77-for-device", adding)

        // Changing what it says it's for doesn't help.
        pairing.start(.scan)
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertTrue(pairing.scanned(forDevice.replacingOccurrences(of: "BOUND1D:", with: "BOUND1P:")))
        try await Task.sleep(for: .seconds(1))
        XCTAssertNil(sam.askedAbout)
        XCTAssertNil(pairing.name)

        // The digits for a new device of somebody else.
        let digits = try sam.showDigits()
        pairing.start(.type)
        pairing.typed(digits)
        try await wait(for: "the warning") { self.pairing.stage == .warning(.wrongCode) }
        try await wait(for: "the other's end") { sam.ending == .wrongCode }
        try await take("78-wrong", adding)

        // The other way round.
        model.stopPairing()
        model.addDevice()
        pairing.start(.scan)
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertTrue(pairing.scanned(try sam.showCodeToPerson()))
        XCTAssertEqual(pairing.stage, .warning(.codeForPerson))
        XCTAssertNil(sam.askedAbout)
        XCTAssertEqual(names, [])
        XCTAssertEqual(identity.devices().count, 2)
    }

    func testAnotherDeviceNearbyAnswersFirst() async throws {
        let sam = try OtherDevice(person: "Sam", makePairingLink: table.makeLink), eve = try OtherDevice(person: "Eve", makePairingLink: table.makeLink)
        defer { sam.stop(); eve.stop() }
        let digits = try sam.showDigitsToPerson()
        _ = try eve.showDigitsToPerson(beginning: String(digits.prefix(2)))

        // Whoever says nothing is passed over.
        eve.isSilent = true
        try await startAdding(.type)
        pairing.typed(digits)
        try await wait(for: "the question") { self.pairing.stage == .askToAddPerson(name: "Sam", isKnown: false) }
        XCTAssertNil(eve.askedAbout)
        XCTAssertNil(eve.ending)
        XCTAssertEqual(WrongCodes().kept(), Data(), "a right answer")
        model.stopPairing()

        // An answer that's wrong ends it. The next time, the other comes first.
        eve.isSilent = false
        sam.isSilent = true
        let again = try sam.showDigitsToPerson()
        _ = try eve.showDigitsToPerson(beginning: String(again.prefix(2)))
        model.addPerson()
        pairing.start(.type)
        pairing.typed(again)
        try await wait(for: "the warning") { self.pairing.stage == .warning(.wrongCodeOthersNear) }
        XCTAssertEqual(eve.ending, .wrongCode)
        XCTAssertEqual(WrongCodes().kept().count, 32)
        try await take("79-others-near", adding)
        sam.isSilent = false
        pairing.start(pairing.entry)
        pairing.typed(again)
        try await wait(for: "the question") { self.pairing.stage == .askToAddPerson(name: "Sam", isKnown: false) }
        XCTAssertEqual(names, [])
    }

    func testFiveWrongCodesLeaveOnlyTheQRCode() async throws {
        let sam = try OtherDevice(person: "Sam", makePairingLink: table.makeLink)
        defer { sam.stop() }
        try await startAdding(.type)
        for _ in 0..<5 {
            let digits = try sam.showDigitsToPerson()
            pairing.start(.type)
            pairing.typed(digits.dropLast() + (digits.last == "0" ? "1" : "0"))
            try await wait(for: "the warning") { self.pairing.stage == .warning(.wrongCode) }
        }
        // A right one doesn't help now, not even after Bound was closed.
        try await restart()
        model.addPerson()
        pairing.start(.type)
        pairing.typed(try sam.showDigitsToPerson())
        try await wait(for: "the end") { self.pairing.stage == .ended(.tooManyWrongCodes) }
        XCTAssertNil(sam.askedAbout)
        try await take("79-too-many", adding)

        pairing.start(.showCode)
        try await wait(for: "the code") { self.pairing.code != nil }
        try sam.scan(pairing.code!.text)
        try await wait(for: "the question") { self.pairing.stage == .askToAddPerson(name: "Sam", isKnown: false) }
        model.stopPairing()

        // An hour later. The count says how long after the restart it was, and nobody can wait for that here.
        var count = WrongCodes().kept()
        for start in stride(from: count.startIndex, to: count.endIndex, by: 32) {
            var uptime = count[start + 16..<start + 24].reduce(UInt64(0)) { $0 << 8 | UInt64($1) }
            try XCTSkipIf(uptime < 3700, "This Mac just started.")
            uptime -= 3600
            count.replaceSubrange(start + 16..<start + 24, with: (0..<8).map { UInt8(truncatingIfNeeded: uptime >> (56 - 8 * $0)) })
        }
        WrongCodes().keep(count: count)
        model.addPerson()
        pairing.start(.type)
        pairing.typed(try sam.showDigitsToPerson())
        try await wait(for: "the question") { self.pairing.stage == .askToAddPerson(name: "Sam", isKnown: false) }
    }

    func testDigitsBeginUnlikeOthersNearby() async throws {
        let others = try (0..<98).map { number in
            let link = table.makeLink { _ in }
            try link.listen(as: String(format: "%02d", number) + "-somebody", bluetooth: nil)
            return link
        }
        defer { others.forEach { $0.stop() } }
        try await startAdding(.showDigits)
        for _ in 0..<5 {
            pairing.start(.showDigits)
            try await wait(for: "the digits") { self.pairing.digits != nil }
            XCTAssertTrue(["98", "99"].contains(pairing.digits!.prefix(2)), pairing.digits!)
        }
    }

    func testARestartIsTold() {
        XCTAssertFalse(restartMark.isEmpty)
        XCTAssertEqual(WrongCodes().uptime().restart, restartMark)
        XCTAssertGreaterThanOrEqual(Double(WrongCodes().uptime().seconds) + 1, ProcessInfo.processInfo.systemUptime)
    }

    func testBothDevicesHaveTheSamePeople() async throws {
        let sam = try await addSam()
        try await wait(for: "the phone to have them") { self.phone.people?.people.map(\.name) == ["Sam"] }
        XCTAssertEqual(phone.people?.ownName, "Ana")
        try phone.rename(sam.id, to: "Sammy")
        try await wait(for: "the new name") { self.names == ["Sammy"] }
        XCTAssertEqual(sam.other.people?.people.map(\.name), ["Ana"])
        try await take("80-list", list)
        try await take("81-person", screen(.person(sam.id)))
        try await take("82-rename", screen(.rename(sam.id)))

        // The phone hears of a removal later, also if it changed the same person meanwhile.
        phone.goAway()
        try await wait(for: "the phone to leave") { self.model.nearby.devices.isEmpty }
        try phone.rename(sam.id, to: "Samuel")
        let removed = await model.remove(model.people!.people[0])
        XCTAssertTrue(removed)
        XCTAssertEqual(names, [])
        XCTAssertEqual(model.people?.devicesNotUpdated, identity.devices().filter { !$0.isThisDevice }.map(\.id))
        try await take("83-not-updated", AnyView(NavigationStack { DeviceNavigation { Screen("Devices") { DeviceCards(identity: identity) } buttons: {} } }))
        try phone.meetOthers(makeLink: network.makeLink)
        try await wait(for: "the phone to forget them") { self.phone.people?.people.isEmpty == true }
        try await wait(for: "the end of Not updated") { self.model.people?.devicesNotUpdated == [] }
        XCTAssertEqual(names, [])

        // In person, they can come back.
        try await add(sam.other)
        try await wait(for: "both to have them again") { self.names == ["Sam"] && self.phone.people?.people.count == 1 }
        XCTAssertEqual(model.people?.people[0].status, .ready)
    }

    func testANewDeviceAndANewNameAreShownUntilSeen() async throws {
        let sam = try await addSam()
        XCTAssertNil(model.newDevice(of: model.people!.people[0]))
        let tablet = try OtherDevice()
        defer { tablet.stop() }
        try await sam.other.addDevice(tablet, named: "Tablet")
        try sam.other.call(themselves: "Samuel")
        try await add(sam.other)
        let person = model.people!.people[0]
        XCTAssertEqual(person.devices, 2)
        XCTAssertNotNil(model.newDevice(of: person))
        try await take("84-new-device", list)
        try await take("85-person", screen(.person(sam.id)))
        try await take("86-changes", screen(.changes(sam.id)))
        model.sawChanges(of: person)
        XCTAssertNil(model.newDevice(of: person))
        XCTAssertEqual([person.name, person.newName], ["Samuel", nil], "a person who's added again has the name that was approved")
    }

    /// With the confirmation that removed the phone.
    func testWhoeverARemovedDeviceAddedStays() async throws {
        try await wait(for: "the name") { self.model.people != nil }
        let kim = try await addKimOnThePhone()
        defer { kim.stop() }
        _ = try await model.vault.remove(identity.devices().first { !$0.isThisDevice }!.id, confirmed: LAContext())
        await model.load()
        XCTAssertEqual(model.people?.people.map(\.status), [.ready])
    }

    /// Here, another device made the change, and the owner is asked later.
    func testTheOwnerCanApproveLater() async throws {
        let kim = try await addKimOnThePhone()
        defer { kim.stop() }
        phone.goAway()
        var rules = identity.devices().first { !$0.isThisDevice }!.rules
        rules.usesRelay = false
        let change = try identity.setRules(device: identity.devices().first { !$0.isThisDevice }!.id, rules: rules, now: UInt64(Date.now.timeIntervalSince1970))
        let signature = try await model.vault.signChange(change.toSign(), confirmed: LAContext())
        _ = try await model.vault.withPeople { _, store, _ in try change.finish(store: store, signature: signature) }
        await model.load()
        XCTAssertEqual(model.people?.people.map(\.status), [.needsApproval])
        try await take("87-paused", list)
        try await take("88-person", screen(.person(model.people!.people[0].id)))
        try await take("89-approve", screen(.approve))

        try await model.vault.approvePeople(confirmed: LAContext())
        await model.load()
        XCTAssertEqual(model.people?.people.map(\.status), [.ready])
    }

    func testTwoPeopleWithOneName() async throws {
        let sam = try await addSam()
        let other = try OtherDevice(person: "Sam", makePairingLink: table.makeLink)
        defer { other.stop() }
        let added = try await add(other)
        XCTAssertEqual(added.sameName, [sam.id])
        try await take("90-replaced", AnyView(AddedPersonView(added: added)))
        try await take("91-added", AnyView(AddedPersonView(added: AddedPerson(id: added.id, name: "Kim", sameName: []))))
    }

    // MARK: - What the tests have in common

    private var list: AnyView { AnyView(DeviceNavigation { PeopleView(identity: identity) }) }
    private var adding: AnyView { AnyView(PairingView(pairing: pairing)) }
    private func screen(_ step: PeopleStep) -> AnyView { AnyView(NavigationStack { step.screen }) }
    private func take(_ name: String, _ view: AnyView) async throws { try await capture(name, [("people", view, sheet)]) }

    /// Opens "Add a person" at the right place.
    private func startAdding(_ entry: PairingModel.Entry) async throws {
        let isNamed = await model.setOwnName("Ana")
        XCTAssertTrue(isNamed)
        model.addPerson()
        pairing.start(entry)
        try await Task.sleep(for: .milliseconds(200))
        if entry == .showCode { try await wait(for: "the code") { self.pairing.code != nil } }
    }

    private func addKimOnThePhone() async throws -> OtherDevice {
        let kim = try OtherDevice(person: "Kim", makePairingLink: table.makeLink)
        let isNamed = await model.setOwnName("Ana")
        XCTAssertTrue(isNamed)
        try await wait(for: "the name") { self.phone.people?.ownName == "Ana" }
        try await phone.add(kim)
        try await wait(for: "the person") { self.names == ["Kim"] }
        return kim
    }
}
