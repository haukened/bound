import CoreImage
import XCTest

/// Adds people with `OtherDevice` over this computer's own network.
@MainActor
final class PeopleTests: AppTestCase {
    func testAddRenameAndRemoveAPerson() throws {
        createIdentity()
        app.buttons["Later"].tap()
        app.tabBars.buttons["People"].tap()
        XCTAssertTrue(app.staticTexts["No people"].waitForExistence(timeout: 30))
        capture("70-no-people")

        // The owner's own name comes first, once.
        app.buttons["Add a person"].tap()
        XCTAssertTrue(app.staticTexts["Your name"].waitForExistence(timeout: 30))
        XCTAssertFalse(app.buttons["Continue"].isEnabled)
        capture("71-own-name")
        app.textFields["Name"].tap()
        app.textFields["Name"].typeText("Ana")
        app.buttons["Continue"].tap()

        // The other person types what this iPhone shows.
        allowCamera()
        XCTAssertTrue(app.staticTexts["Add a person"].exists)
        capture("72-scan")
        app.buttons["Show my code"].tap()
        XCTAssertTrue(app.staticTexts["Scan with Bound on their phone"].waitForExistence(timeout: 30))
        XCTAssertTrue(app.buttons["Scan their code"].exists)
        XCTAssertTrue(app.images["Pairing code, changing every 5 seconds"].waitForExistence(timeout: 30))
        capture("73-code")
        app.buttons["Use a code instead"].tap()
        let sam = try OtherDevice(person: "Sam")
        defer { sam.stop() }
        try sam.type(shownDigits())
        XCTAssertTrue(app.staticTexts["Add Sam?"].waitForExistence(timeout: 30))
        XCTAssertTrue(app.staticTexts["You can send each other files."].exists)
        wait(for: "the other question") { sam.askedAbout == "Ana" }
        capture("74-ask")
        app.buttons["Add"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.staticTexts["Sam added"].waitForExistence(timeout: 30))
        capture("75-added")
        wait(for: "the other to finish") { sam.finished }
        XCTAssertEqual(sam.people?.people.map(\.name), ["Ana"])
        app.buttons["Done"].tap()
        XCTAssertTrue(person("Sam").waitForExistence(timeout: 30))
        capture("76-people")

        // They're still there after a restart, and so is the owner's name.
        app.terminate()
        app.launch()
        XCTAssertTrue(app.tabBars.buttons["You"].waitForExistence(timeout: 30))
        app.tabBars.buttons["You"].tap()
        XCTAssertTrue(app.buttons["Your name, Ana"].waitForExistence(timeout: 30))
        capture("77-you")
        app.tabBars.buttons["People"].tap()
        XCTAssertTrue(person("Sam").waitForExistence(timeout: 30))
        person("Sam").tap()
        XCTAssertTrue(app.staticTexts["Last contact: Today"].waitForExistence(timeout: 30))
        XCTAssertTrue(element("Sends through, Only nearby").exists)
        XCTAssertTrue(element("Devices, 1 device").exists)
        capture("78-person")

        app.buttons["Name, Sam"].tap()
        let field = app.textFields["Name"]
        XCTAssertTrue(field.waitForExistence(timeout: 30))
        field.tap()
        field.typeText("my")
        capture("79-rename")
        app.buttons["Save"].tap()
        XCTAssertTrue(app.buttons["Name, Sammy"].waitForExistence(timeout: 30))

        // Removing asks, but needs no passcode.
        app.buttons["Remove"].tap()
        XCTAssertTrue(app.alerts["Remove Sammy?"].waitForExistence(timeout: 30))
        capture("80-remove")
        app.alerts.buttons["Cancel"].tap()
        XCTAssertTrue(app.buttons["Name, Sammy"].exists)
        app.buttons["Remove"].tap()
        app.alerts.buttons["Remove"].tap()
        XCTAssertTrue(app.staticTexts["No people"].waitForExistence(timeout: 30))
    }

    func testEveryWayThatAddingEnds() throws {
        createIdentity()
        app.buttons["Later"].tap()
        let sam = try OtherDevice(person: "Sam"), other = try OtherDevice(person: "Sam")
        defer { sam.stop(); other.stop() }
        openPeople()

        // Nobody is added unless both agree.
        sam.answer = .no
        try type(sam.showDigitsToPerson())
        XCTAssertTrue(app.staticTexts["Not added, declined"].waitForExistence(timeout: 30))
        capture("81-declined")
        sam.answer = .wait
        app.buttons["Start again"].tap()
        try typeAgain(sam.showDigitsToPerson())
        XCTAssertTrue(app.staticTexts["Add Sam?"].waitForExistence(timeout: 30))
        app.buttons["Add"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.staticTexts["Sam has to approve"].waitForExistence(timeout: 30))
        capture("82-waiting")
        app.buttons["Cancel"].tap()
        XCTAssertTrue(app.staticTexts["No people"].waitForExistence(timeout: 30))
        XCTAssertEqual(sam.people?.people, [])

        // The connection is lost at the last step, and adding again repairs it.
        sam.answer = .yes
        sam.leavesBeforeSaving = true
        app.buttons["Add a person"].tap()
        try type(sam.showDigitsToPerson())
        agree(to: "Add Sam?")
        XCTAssertTrue(app.staticTexts["Not finished"].waitForExistence(timeout: 30))
        XCTAssertTrue(app.staticTexts["Add Sam again."].exists)
        capture("83-unfinished")
        sam.leavesBeforeSaving = false
        app.buttons["Start again"].tap()
        try typeAgain(sam.showDigitsToPerson())
        XCTAssertTrue(app.staticTexts["Add Sam again?"].waitForExistence(timeout: 30))
        capture("84-again")
        agree(to: "Add Sam again?")
        XCTAssertTrue(app.staticTexts["Sam added"].waitForExistence(timeout: 30))
        XCTAssertFalse(app.staticTexts["Did they replace one of these?"].exists)
        app.buttons["Done"].tap()
        XCTAssertTrue(person("Sam").waitForExistence(timeout: 30))
        XCTAssertEqual(people("Sam"), 1)
        XCTAssertEqual(sam.people?.people.count, 1)

        // Somebody else with the same name.
        app.buttons["Add a person"].tap()
        try type(other.showDigitsToPerson())
        agree(to: "Add Sam?")
        XCTAssertTrue(app.staticTexts["Did they replace one of these?"].waitForExistence(timeout: 30))
        XCTAssertTrue(app.buttons["Keep both"].exists)
        capture("85-replaced")
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Sam, Added ' AND label ENDSWITH 'Remove'")).firstMatch.tap()
        XCTAssertTrue(app.alerts["Remove Sam?"].waitForExistence(timeout: 30))
        app.alerts.buttons["Remove"].tap()
        XCTAssertTrue(person("Sam").waitForExistence(timeout: 30))
        XCTAssertEqual(people("Sam"), 1)
    }

    func testWrongAndReusedCodesWarn() throws {
        createIdentity()
        app.buttons["Later"].tap()
        let sam = try OtherDevice(person: "Sam"), thief = try OtherDevice(person: "Eve")
        defer { sam.stop(); thief.stop() }
        openPeople()

        let digits = try sam.showDigitsToPerson()
        type(digits.dropLast() + (digits.last == "0" ? "1" : "0"))
        expectWarning("Wrong code", "Check that you're both adding the same thing. Nothing was added.")
        capture("86-wrong")
        wait(for: "the other device to stop") { sam.ending == .wrongCode }
        app.buttons["Start again"].tap()

        // Digits for a device never add a person.
        try typeAgain(sam.showDigits())
        expectWarning("Wrong code", "Check that you're both adding the same thing. Nothing was added.")
        app.buttons["Start again"].tap()
        XCTAssertTrue(app.buttons["Cancel"].waitForExistence(timeout: 30))
        app.buttons["Cancel"].tap()
        // The button behind the closing sheet can't be tapped yet.
        XCTAssertTrue(app.buttons["Cancel"].waitForNonExistence(timeout: 30))

        // Two devices scan what this iPhone shows.
        app.buttons["Add a person"].tap()
        XCTAssertTrue(app.buttons["Show my code"].waitForExistence(timeout: 30))
        app.buttons["Show my code"].tap()
        sam.answer = .wait
        let code = try shownCode()
        try sam.scan(code)
        XCTAssertTrue(app.staticTexts["Add Sam?"].waitForExistence(timeout: 30))
        try thief.scan(code)
        expectWarning("Someone else used this code", "Someone may be interfering. Nothing was added.")
        capture("87-used-twice")
        wait(for: "the others' warnings") { sam.ending == .codeUsedTwice && thief.ending == .codeUsedTwice }
        app.buttons["Start again"].tap()
        XCTAssertNotEqual(try shownCode(), code)
        app.buttons["Cancel"].tap()
        XCTAssertTrue(app.staticTexts["No people"].waitForExistence(timeout: 30))
    }

    func testGoesOnToTheDeviceWhoseCodeWasTyped() throws {
        createIdentity()
        app.buttons["Later"].tap()
        let sam = try OtherDevice(person: "Sam"), eve = try OtherDevice(person: "Eve")
        defer { sam.stop(); eve.stop() }
        openPeople()

        // Another one nearby shows a code that begins the same, and says nothing.
        eve.isSilent = true
        let digits = try sam.showDigitsToPerson()
        let others = try eve.showDigitsToPerson(beginning: String(digits.prefix(2)))
        // Whoever shows a code next sees both.
        let looked = expectation(description: "a look around")
        Task {
            // The network takes a moment to accept a new name.
            try await Task.sleep(for: .seconds(3))
            let link = PairingLink { _ in }, start = ContinuousClock.now
            let names = await link.lookAround().names
            XCTAssertLessThan(ContinuousClock.now - start, .seconds(1))
            XCTAssertGreaterThanOrEqual(names.filter { $0.hasPrefix(others.prefix(2) + "-") }.count, 2, "\(names)")
            looked.fulfill()
        }
        wait(for: [looked], timeout: 30)
        type(digits)
        XCTAssertTrue(app.staticTexts["Add Sam?"].waitForExistence(timeout: 30))
        XCTAssertNil(eve.ending)
        app.buttons["Cancel"].tap()
        XCTAssertTrue(app.staticTexts["No people"].waitForExistence(timeout: 30))
        eve.stop()

        // The only one is so slow that its connection is given up. Bound comes back.
        sam.isSilent = true
        app.buttons["Add a person"].tap()
        try type(sam.showDigitsToPerson())
        wait(for: "a connection") { sam.connections > 0 }
        let started = expectation(description: "the first ones")
        DispatchQueue.main.asyncAfter(deadline: .now() + 4) { started.fulfill() }
        wait(for: [started], timeout: 30)
        let first = sam.connections
        wait(for: "another connection", atMost: 60) { sam.connections > first }
        sam.isSilent = false
        XCTAssertTrue(app.staticTexts["Add Sam?"].waitForExistence(timeout: 60))
        app.buttons["Cancel"].tap()

        // After five wrong answers, only the camera helps.
        for _ in 0..<5 {
            XCTAssertTrue(app.staticTexts["No people"].waitForExistence(timeout: 30))
            app.buttons["Add a person"].tap()
            let digits = try sam.showDigitsToPerson()
            type(digits.dropLast() + (digits.last == "0" ? "1" : "0"))
            XCTAssertTrue(app.staticTexts["Wrong code"].waitForExistence(timeout: 30))
            app.buttons["Start again"].tap()
            app.buttons["Cancel"].tap()
        }
        app.terminate()
        app.launch()
        app.tabBars.buttons["People"].tap()
        app.buttons["Add a person"].tap()
        try type(sam.showDigitsToPerson())
        XCTAssertTrue(app.staticTexts["Not added, too many wrong codes"].waitForExistence(timeout: 30))
        XCTAssertTrue(app.staticTexts["Scan the code instead, or try again in an hour."].exists)
        XCTAssertNil(sam.askedAbout)
        capture("89-too-many")
        app.buttons["Scan the code"].tap()
        XCTAssertTrue(app.buttons["Enter code"].waitForExistence(timeout: 30))
    }

    func testCodesForDevicesAndPeopleAreNeverMixed() throws {
        let sam = try OtherDevice(person: "Sam")
        defer { sam.stop() }
        app.launchEnvironment["BOUND_TEST_SCAN"] = try sam.codeForDevice()
        createIdentity()
        app.buttons["Later"].tap()
        app.tabBars.buttons["People"].tap()
        app.buttons["Add a person"].tap()
        giveOwnName()
        allowOnlyCamera()
        expectWarning("This code adds a device", "It's only for your own devices. Nothing was added.")
        capture("88-for-device")
        app.buttons["Start again"].tap()
        XCTAssertTrue(app.buttons["Enter code"].waitForExistence(timeout: 30))
        app.buttons["Cancel"].tap()
        XCTAssertTrue(app.staticTexts["No people"].waitForExistence(timeout: 30))

        app.terminate()
        app.launchEnvironment["BOUND_TEST_SCAN"] = try sam.showCodeToPerson()
        app.launch()
        XCTAssertTrue(app.buttons["Add a device"].waitForExistence(timeout: 30))
        app.buttons["Add a device"].tap()
        expectWarning("This code adds a person", "Nothing was added.")
        capture("89-for-person")
        XCTAssertNil(sam.askedAbout)
        app.buttons["Start again"].tap()
        XCTAssertTrue(app.buttons["Enter code"].waitForExistence(timeout: 30))
    }

    func testAllDevicesKnowTheSamePeople() throws {
        let mac = try pairWithMac()
        defer { mac.stop() }
        let sam = try OtherDevice(person: "Sam"), kim = try OtherDevice(person: "Kim")
        defer { sam.stop(); kim.stop() }
        openPeople()
        try type(sam.showDigitsToPerson())
        agree(to: "Add Sam?")
        XCTAssertTrue(app.buttons["Done"].waitForExistence(timeout: 30))
        app.buttons["Done"].tap()
        wait(for: "the Mac to have them") { mac.people?.people.map(\.name) == ["Sam"] }
        try mac.rename(mac.people!.people[0].id, to: "Sammy")
        XCTAssertTrue(person("Sammy").waitForExistence(timeout: 30))

        // The Mac hears of the removal once it's back.
        mac.goAway()
        person("Sammy").tap()
        XCTAssertTrue(app.buttons["Remove"].waitForExistence(timeout: 30))
        app.buttons["Remove"].tap()
        app.alerts.buttons["Remove"].tap()
        XCTAssertTrue(app.staticTexts["No people"].waitForExistence(timeout: 30))
        app.tabBars.buttons["You"].tap()
        XCTAssertTrue(app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'My Mac, Not updated'")).firstMatch.waitForExistence(timeout: 30))
        capture("90-not-updated")
        try mac.meetOthers()
        XCTAssertTrue(app.buttons["My Mac, Software keys, Nearby"].waitForExistence(timeout: 30))
        wait(for: "the Mac to forget them") { mac.people?.people.isEmpty == true }

        // Whoever the Mac adds stays when it's removed, with one confirmation for both.
        try type(for: kim, on: mac)
        app.tabBars.buttons["People"].tap()
        XCTAssertTrue(person("Kim").waitForExistence(timeout: 30))
        app.tabBars.buttons["You"].tap()
        row("My Mac").tap()
        XCTAssertTrue(app.buttons["Remove"].waitForExistence(timeout: 30))
        app.buttons["Remove"].tap()
        app.alerts.buttons["Remove"].tap()
        confirmIfAsked()
        XCTAssertTrue(row("My Mac").waitForNonExistence(timeout: 30))
        app.tabBars.buttons["People"].tap()
        XCTAssertTrue(person("Kim").waitForExistence(timeout: 30))
        XCTAssertFalse(app.buttons["Kim, Sending paused"].exists)
        XCTAssertFalse(app.buttons["Sending paused, Some people need your approval"].exists)
    }

    /// He gets another device and a new name, and then his devices change apart from each other.
    func testFollowWhatChangesForSomebody() throws {
        createIdentity()
        app.buttons["Later"].tap()
        let sam = try OtherDevice(person: "Sam"), tablet = try OtherDevice()
        defer { sam.stop(); tablet.stop() }
        openPeople()
        try add(person: sam, "Sam")
        app.buttons["Done"].tap()
        let done = expectation(description: "the tablet")
        Task {
            try await sam.addDevice(tablet, named: "Tablet")
            done.fulfill()
        }
        wait(for: [done], timeout: 30)
        for device in [sam, tablet] { try device.meetOthers() }

        // It's news until the owner has seen it.
        XCTAssertTrue(app.buttons["Sam, Added a device"].waitForExistence(timeout: 60))
        wait(for: "the tablet to know this iPhone") { tablet.peopleNearby.count == 1 }
        app.terminate()
        app.launch()
        XCTAssertTrue(app.tabBars.buttons["People"].waitForExistence(timeout: 30))
        app.tabBars.buttons["People"].tap()
        XCTAssertTrue(app.buttons["Sam, Added a device"].waitForExistence(timeout: 30))
        app.buttons["Sam, Added a device"].tap()
        let devices = app.buttons["Devices, Added a device: Today, 2 devices"]
        XCTAssertTrue(devices.waitForExistence(timeout: 30))
        devices.tap()
        XCTAssertTrue(element("Device added, Today").waitForExistence(timeout: 30))
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssertTrue(app.buttons["Devices, 2 devices"].waitForExistence(timeout: 30))
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssertTrue(app.buttons["Sam, Nearby"].waitForExistence(timeout: 60))

        try sam.call(themselves: "Samuel")
        sam.goAway()
        try sam.meetOthers()
        XCTAssertTrue(app.buttons["Sam, New name"].waitForExistence(timeout: 60))
        app.buttons["Sam, New name"].tap()
        XCTAssertTrue(app.buttons["Now called Samuel, Use"].waitForExistence(timeout: 30))
        XCTAssertTrue(app.buttons["Name, Sam"].exists)
        app.buttons["Now called Samuel, Use"].tap()
        XCTAssertTrue(app.buttons["Name, Samuel"].waitForExistence(timeout: 30))
        XCTAssertFalse(app.buttons["Now called Samuel, Use"].exists)
        app.navigationBars.buttons.firstMatch.tap()

        try changeTwice(sam, tablet, "Samuel")
        app.buttons["Samuel, Sending paused"].tap()
        XCTAssertTrue(element("Sending to Samuel paused, Samuel's devices changed twice. Samuel has to settle it in Bound.").waitForExistence(timeout: 30))
        XCTAssertFalse(app.buttons["Send"].exists)
        app.navigationBars.buttons.firstMatch.tap()

        try sam.meetOthers()
        wait(for: "his devices to find out", atMost: 60) { sam.isInConflict && tablet.isInConflict }
        try sam.settle(with: sam.words)
        XCTAssertTrue(app.buttons["Samuel, Nearby"].waitForExistence(timeout: 120))
        app.buttons["Samuel, Nearby"].tap()
        XCTAssertTrue(app.buttons["Send"].waitForExistence(timeout: 30))
    }

    // MARK: - What the tests have in common

    /// The Mac adds somebody. Neither shows anything on this iPhone.
    private func type(for person: OtherDevice, on mac: OtherDevice) throws {
        try person.type(mac.showDigitsToPerson())
        wait(for: "the Mac to add somebody") { mac.finished && person.finished }
    }

    private func typeAgain(_ digits: String) throws {
        // It goes on with typing.
        let field = app.textFields["Code, 8 digits"]
        XCTAssertTrue(field.waitForExistence(timeout: 30))
        field.typeText(digits)
    }

    private func agree(to question: String) {
        XCTAssertTrue(app.staticTexts[question].waitForExistence(timeout: 30))
        app.buttons["Add"].tap()
        confirmIfAsked()
    }

    private func element(_ label: String) -> XCUIElement { app.descendants(matching: .any)[label].firstMatch }
    private func people(_ name: String) -> Int { app.buttons.matching(NSPredicate(format: "label == %@", name)).count }

    /// The warning fills the screen, and starting again is the only way on.
    private func expectWarning(_ title: String, _ text: String) {
        XCTAssertTrue(app.staticTexts[title].waitForExistence(timeout: 30))
        XCTAssertTrue(app.staticTexts[text].exists)
        XCTAssertEqual(app.buttons.allElementsBoundByIndex.map(\.label), ["Start again"])
    }

    /// Reads the QR code on the screen, as a camera would.
    private func shownCode() throws -> String {
        XCTAssertTrue(app.images["Pairing code, changing every 5 seconds"].waitForExistence(timeout: 30))
        let detector = CIDetector(ofType: CIDetectorTypeQRCode, context: nil, options: [CIDetectorAccuracy: CIDetectorAccuracyHigh])
        for _ in 0..<20 {
            let image = CIImage(image: XCUIScreen.main.screenshot().image)!
            if let text = detector?.features(in: image).compactMap({ ($0 as? CIQRCodeFeature)?.messageString }).first { return text }
        }
        return try XCTUnwrap(nil, "The code can't be read")
    }
}
