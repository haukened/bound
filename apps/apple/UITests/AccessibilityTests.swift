import XCTest

/// Runs Apple's accessibility audit on the main screens: labels, contrast, sizes of controls, and text
/// that's cut off.
@MainActor
final class AccessibilityTests: AppTestCase {
    private var problems: [String] = []

    func testScreens() throws { try visitScreens() }

    /// Nothing may be cut off or out of reach, even with the largest text.
    func testScreensWithTheLargestText() throws {
        app.launchArguments += ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        try visitScreens()
    }

    func testPeople() throws { try visitPeople() }

    func testPeopleWithTheLargestText() throws {
        app.launchArguments += ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        try visitPeople()
    }

    func testPeopleNearby() throws { try visitPeopleNearby() }

    func testPeopleNearbyWithTheLargestText() throws {
        app.launchArguments += ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        try visitPeopleNearby()
    }

    func testPeopleWhoChange() throws { try visitPeopleWhoChange() }

    func testPeopleWhoChangeWithTheLargestText() throws {
        app.launchArguments += ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        try visitPeopleWhoChange()
    }

    func testPeopleFarAway() throws { try visitPeopleFarAway(relay: 3) }

    func testPeopleFarAwayWithTheLargestText() throws {
        app.launchArguments += ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        try visitPeopleFarAway(relay: 4)
    }

    func testAnyDevice() throws { try visitAnyDevice() }

    func testAnyDeviceWithTheLargestText() throws {
        app.launchArguments += ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        try visitAnyDevice()
    }

    func testFolders() throws { try visitFolders() }

    func testFoldersWithTheLargestText() throws {
        app.launchArguments += ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        try visitFolders()
    }

    func testDeletion() throws { try visitDeletion(relay: 4) }

    func testDeletionWithTheLargestText() throws {
        app.launchArguments += ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        try visitDeletion(relay: 5)
    }

    func testPeopleAfterRecovery() throws { try visitPeopleAfterRecovery(relay: 7) }

    func testPeopleAfterRecoveryWithTheLargestText() throws {
        app.launchArguments += ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        try visitPeopleAfterRecovery(relay: 8)
    }

    /// Looks through the people that the relay had. The first time, Bound is closed before the answer, and somebody
    /// is removed.
    private func visitPeopleAfterRecovery(relay number: Int) throws {
        let code = try relayCode(number), isLarge = !app.launchArguments.isEmpty
        let lost = try OtherDevice(person: "Ana"), others = try ["Kim", "Sam"].map { try OtherDevice(person: $0) }
        defer { for device in [lost] + others { device.stop() } }
        add(relay: code, to: lost)
        let added = expectation(description: "the people")
        Task {
            for other in others { try await lost.add(other) }
            added.fulfill()
        }
        wait(for: [added], timeout: 30)
        try lost.useOnlyRelay()
        wait(for: "the relay") { lost.isOnline }
        let online = Date.now
        wait(for: "it to have the list") { online < .now - 3 }
        lost.stop()

        app.launch()
        recover(with: lost.words)
        let title = app.staticTexts["Your people"]
        XCTAssertTrue(title.waitForExistence(timeout: 60))
        XCTAssertTrue(app.staticTexts["Remove anyone who shouldn't be here."].exists)
        let rows = ["Kim", "Sam"].map { app.buttons["\($0), Added \(Date.now.formatted(.dateTime.month().day().year())), Remove"] }
        XCTAssertTrue(rows.allSatisfy(\.exists), app.buttons.allElementsBoundByIndex.map(\.label).joined(separator: "; "))
        audit("check-people")
        if isLarge {
            _ = reach(rows[1])
            app.swipeUp()
            audit("check-people-end")
        } else {
            app.terminate()
            app.launch()
            XCTAssertTrue(title.waitForExistence(timeout: 30))
            rows[0].tap()
            XCTAssertTrue(app.alerts["Remove Kim?"].waitForExistence(timeout: 30))
            app.alerts.buttons["Remove"].tap()
            XCTAssertTrue(app.buttons["Continue"].waitForExistence(timeout: 30))
            XCTAssertFalse(rows[0].exists || app.buttons["Keep all"].exists)
            audit("check-people-removed")
        }
        app.buttons[isLarge ? "Keep all" : "Continue"].tap()
        // The device that added them is gone, so the owner has to confirm it.
        confirmIfAsked()
        if isLarge {
            XCTAssertTrue(app.staticTexts["Recovered"].waitForExistence(timeout: 30))
            app.buttons["Done"].tap()
        }
        let people = app.tabBars.buttons["People"]
        XCTAssertTrue(people.waitForExistence(timeout: 30))
        app.terminate()
        app.launch()
        XCTAssertTrue(people.waitForExistence(timeout: 30), "asked again")
        people.tap()
        XCTAssertTrue(app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Sam'")).firstMatch.waitForExistence(timeout: 30))
        XCTAssertEqual(app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Kim'")).firstMatch.exists, isLarge)
        XCTAssertFalse(app.buttons.matching(NSPredicate(format: "label CONTAINS 'paused'")).firstMatch.exists)
        XCTAssertEqual(problems, [])
    }

    /// Deletes the identity while the relay is offline, and then hears that another device did it.
    private func visitDeletion(relay number: Int) throws {
        let code = try relayCode(number)
        let relay = try SlowRelay(to: ProcessInfo.processInfo.environment["BOUND_TEST_RELAY"]!)
        app.launchEnvironment["BOUND_TEST_RELAY"] = relay.address
        createIdentity()
        app.buttons["Later"].tap()
        let mac = try OtherDevice()
        defer { mac.stop(); relay.stop() }
        try add(mac, "My Mac")
        try mac.meetOthers()
        add(relay: code, to: mac)
        app.tabBars.buttons["You"].tap()
        XCTAssertTrue(app.buttons["Relay, Online"].waitForExistence(timeout: 60))
        reach(app.buttons["Settings"]).tap()
        XCTAssertTrue(app.switches["Debug logging"].firstMatch.waitForExistence(timeout: 30))
        let delete = app.buttons["Delete my identity"]
        if !app.launchArguments.isEmpty {
            _ = reach(delete)
            app.swipeUp()
            audit("settings-end")
        }
        reach(delete).tap()
        XCTAssertTrue(app.staticTexts["Delete your identity?"].waitForExistence(timeout: 30))
        audit("delete")
        _ = reach(app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'What stays'")).firstMatch)
        app.swipeUp()
        audit("delete-end")

        relay.turn(off: true)
        app.buttons["Delete"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.staticTexts["Not deleted yet"].waitForExistence(timeout: 60))
        XCTAssertTrue(app.staticTexts["relay.example, Offline"].exists)
        audit("not-deleted")
        app.swipeUp()
        audit("not-deleted-end")

        let done = expectation(description: "the Mac to delete it")
        Task {
            try await mac.deleteAtRelays()
            done.fulfill()
        }
        wait(for: [done], timeout: 30)
        relay.turn(off: false)
        app.buttons["Cancel"].tap()
        app.tabBars.buttons["Home"].tap()
        let card = app.buttons["Your relay doesn't know you, Did you delete your identity on another device?"]
        XCTAssertTrue(card.waitForExistence(timeout: 60))
        audit("forgotten")
        reach(card).tap()
        XCTAssertTrue(app.staticTexts["Status, Doesn't know you"].waitForExistence(timeout: 30))
        audit("forgotten-relay")
        XCTAssertEqual(problems, [])
    }

    /// Sends something to a person through their relay, and to one who has none.
    private func visitPeopleFarAway(relay number: Int) throws {
        let code = try relayCode(number, isTheirs: true)
        let relay = try SlowRelay(to: ProcessInfo.processInfo.environment["BOUND_TEST_THEIR_RELAY"]!)
        app.launchEnvironment["BOUND_TEST_THEIR_RELAY"] = relay.address
        let sam = try OtherDevice(person: "Sam"), kim = try OtherDevice(person: "Kim")
        defer { sam.stop(); kim.stop(); relay.stop() }
        createIdentity()
        app.buttons["Later"].tap()
        add(relay: code, to: sam)
        openPeople()
        try add(person: sam, "Sam")
        app.buttons["Done"].tap()
        try sam.useRelays()
        wait(for: "Sam's relay") { sam.isOnline }
        app.buttons["Add a person"].tap()
        XCTAssertTrue(app.buttons["Enter code"].waitForExistence(timeout: 30))
        try add(person: kim, "Kim")
        app.buttons["Done"].tap()

        app.tabBars.buttons["Home"].tap()
        pickPhoto()
        reach(app.buttons["Kim"]).tap()
        let warning = app.staticTexts["Kim has no relay. Open Bound near each other."]
        XCTAssertTrue(warning.waitForExistence(timeout: 30))
        _ = reach(warning)
        audit("send-to-nobody-near")
        reach(app.buttons["Sam"]).tap()
        XCTAssertTrue(warning.waitForNonExistence(timeout: 30))
        send()
        XCTAssertTrue(app.staticTexts["Sent"].waitForExistence(timeout: 60))
        audit("sent-far")
        reach(app.buttons["Done"]).tap()

        relay.turn(off: true)
        pickPhoto()
        reach(app.buttons["Sam"]).tap()
        send()
        XCTAssertTrue(app.staticTexts["Not sent, Sam's relay is offline"].waitForExistence(timeout: 60))
        audit("their-relay-offline")
        relay.turn(off: false)
        XCTAssertTrue(app.staticTexts["Sent"].waitForExistence(timeout: 90))
        XCTAssertEqual(problems, [])
    }

    /// Sends to any of two other devices, and is asked by one of them.
    private func visitAnyDevice() throws {
        let (mac, tablet) = try pairWithMacAndTablet()
        defer { for device in [mac, tablet] { device.stop() } }
        pickPhoto()
        waitForSendTo()
        audit("send-to-any")
        reach(app.buttons["Any of my devices, Save it on the one you want"].firstMatch).tap()
        send()
        wait(for: "both to ask") { [mac, tablet].allSatisfy { $0.files.first?.status == .waiting } }
        audit("sending-to-any")
        try tablet.accept(tablet.files[0])
        XCTAssertTrue(app.staticTexts["Saved on Tablet"].waitForExistence(timeout: 30))
        audit("saved-on-one")
        XCTAssertEqual(problems, [])
    }

    /// Sends a folder to a device, with a person who can't be chosen, and gets it back.
    private func visitFolders() throws {
        let mac = try pairWithMac(), sam = try OtherDevice(person: "Sam"), original = try makeFolder(), name = original.lastPathComponent
        defer {
            for device in [mac, sam] { device.stop() }
            try? FileManager.default.removeItem(at: original)
        }
        openPeople()
        try add(person: sam, "Sam")
        app.buttons["Done"].tap()
        app.tabBars.buttons["Home"].tap()
        pick(folder: name)
        waitForSendTo()
        audit("send-folder")
        let why = app.staticTexts["Folders only go to your own devices. Compress it to send it to a person."]
        _ = reach(why)
        XCTAssertTrue(why.isHittable)
        XCTAssertFalse(app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Sam'")).firstMatch.isEnabled)
        audit("send-folder-people")
        send()
        wait(for: "the offer") { mac.files.first?.status == .waiting }
        try mac.accept(mac.files[0])
        XCTAssertTrue(app.staticTexts["Delivered"].waitForExistence(timeout: 30))
        audit("folder-delivered")
        reach(app.buttons["Done"]).tap()

        _ = try mac.send(folder: mac.place(of: name))
        let save = app.buttons["Save \(name)"]
        XCTAssertTrue(save.waitForExistence(timeout: 30))
        audit("folder-waiting")
        reach(save).tap()
        let received = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@ AND label CONTAINS 'Received'", name)).firstMatch
        XCTAssertTrue(received.waitForExistence(timeout: 30))
        reach(received).tap()
        XCTAssertTrue(app.buttons["Open in Files"].waitForExistence(timeout: 30))
        audit("folder-received")
        XCTAssertEqual(problems, [])
    }

    /// While the sheet slides in, contrast is measured in the wrong places.
    private func waitForSendTo() {
        let title = app.staticTexts["Send to"]
        var place = CGRect.zero
        wait(for: "the sheet to stand still") {
            defer { place = title.frame }
            return title.frame == place
        }
    }

    /// Sends something to a person who's near, and gets something from them.
    private func visitPeopleNearby() throws {
        createIdentity()
        app.buttons["Later"].tap()
        openPeople()
        let sam = try OtherDevice(person: "Sam")
        defer { sam.stop() }
        try type(sam.showDigitsToPerson())
        XCTAssertTrue(app.buttons["Add"].waitForExistence(timeout: 30))
        app.buttons["Add"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.buttons["Done"].waitForExistence(timeout: 30))
        app.buttons["Done"].tap()
        try sam.meetOthers()
        let near = app.buttons["Sam, Nearby"]
        XCTAssertTrue(near.waitForExistence(timeout: 30))
        audit("people-near")
        near.tap()
        XCTAssertTrue(app.buttons["Send"].waitForExistence(timeout: 30))
        audit("person-near")
        pickPhoto()
        waitForSendTo()
        audit("send-to-person")
        send()
        wait(for: "the offer") { sam.files.first?.status == .waiting }
        audit("sending-to-person")
        try sam.accept(sam.files[0])
        XCTAssertTrue(app.staticTexts["Delivered"].waitForExistence(timeout: 30))
        reach(app.buttons["Done"]).tap()
        XCTAssertTrue(app.buttons["Files, 1"].waitForExistence(timeout: 30))
        // With large text it's behind "Send" at first, which counts as within reach.
        if app.buttons["Files, 1"].frame.maxY > app.buttons["Send"].frame.minY { app.swipeUp() }
        app.buttons["Files, 1"].tap()
        XCTAssertTrue(app.staticTexts["Today"].waitForExistence(timeout: 30))
        audit("person-files")

        let picture = UIGraphicsImageRenderer(size: CGSize(width: 320, height: 240)).image { context in
            UIColor.systemOrange.setFill()
            context.fill(CGRect(x: 0, y: 0, width: 320, height: 240))
        }
        let photo = URL.temporaryDirectory.appending(path: "Photo \(UUID().uuidString.prefix(6)).jpg")
        try picture.jpegData(compressionQuality: 0.8)!.write(to: photo)
        defer { try? FileManager.default.removeItem(at: photo) }
        _ = try sam.send(photo, to: sam.people!.people[0].id, mediaType: "image/jpeg", thumbnail: Data(contentsOf: photo))
        app.tabBars.buttons["Home"].tap()
        let card = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "\(photo.lastPathComponent), Sam")).firstMatch
        XCTAssertTrue(card.waitForExistence(timeout: 30))
        audit("waiting-from-person")
        reach(card).tap()
        XCTAssertTrue(app.buttons["Show preview"].waitForExistence(timeout: 30))
        audit("covered")
        reach(app.buttons["Show preview"]).tap()
        XCTAssertTrue(app.images["Preview"].waitForExistence(timeout: 30))
        audit("preview")

        app.tabBars.buttons["You"].tap()
        XCTAssertTrue(app.buttons["Settings"].waitForExistence(timeout: 30))
        reach(app.buttons["Settings"]).tap()
        let shown = app.switches["Show me to people nearby"].firstMatch
        XCTAssertTrue(shown.waitForExistence(timeout: 30))
        reach(shown.switches.firstMatch).tap()
        XCTAssertTrue(app.staticTexts["People can reach you only through your relay."].waitForExistence(timeout: 30))
        if !app.launchArguments.isEmpty { app.swipeUp() }
        audit("not-shown")
        XCTAssertEqual(problems, [])
    }

    /// Somebody gets a new device and a new name, and then their devices change apart from each other.
    private func visitPeopleWhoChange() throws {
        createIdentity()
        app.buttons["Later"].tap()
        let sam = try OtherDevice(person: "Sam"), tablet = try OtherDevice(), kim = try OtherDevice(person: "Kim")
        defer { sam.stop(); tablet.stop(); kim.stop() }
        openPeople()
        try add(person: sam, "Sam")
        app.buttons["Done"].tap()
        app.buttons["Add a person"].tap()
        XCTAssertTrue(app.buttons["Enter code"].waitForExistence(timeout: 30))
        try add(person: kim, "Kim")
        app.buttons["Done"].tap()
        let done = expectation(description: "the tablet")
        Task {
            try await sam.addDevice(tablet, named: "Tablet")
            done.fulfill()
        }
        wait(for: [done], timeout: 30)
        try sam.call(themselves: "Samuel")
        for device in [sam, tablet] { try device.meetOthers() }
        let new = app.buttons["Sam, Added a device"]
        XCTAssertTrue(new.waitForExistence(timeout: 60))
        audit("new-device")
        new.tap()
        XCTAssertTrue(app.buttons["Now called Samuel, Use"].waitForExistence(timeout: 30))
        audit("person-changed")
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssertTrue(app.buttons["Sam, New name"].waitForExistence(timeout: 30))
        audit("new-name")
        app.buttons["Sam, New name"].tap()
        reach(app.buttons["Now called Samuel, Use"]).tap()
        XCTAssertTrue(app.buttons["Name, Samuel"].waitForExistence(timeout: 30))
        app.navigationBars.buttons.firstMatch.tap()
        wait(for: "the tablet to know this iPhone") { tablet.peopleNearby.count == 1 }

        try changeTwice(sam, tablet, "Samuel")
        audit("sending-paused")
        app.buttons["Samuel, Sending paused"].tap()
        XCTAssertTrue(app.buttons["Remove"].waitForExistence(timeout: 30))
        audit("person-paused")
        app.tabBars.buttons["Home"].tap()
        pickPhoto()
        let row = app.buttons["Samuel, Sending paused, their devices changed twice"]
        XCTAssertTrue(row.waitForExistence(timeout: 30))
        XCTAssertFalse(row.isEnabled)
        _ = reach(row)
        audit("send-to-paused")
        XCTAssertEqual(problems, [])
    }

    private func visitPeople() throws {
        createIdentity()
        app.buttons["Later"].tap()
        app.tabBars.buttons["People"].tap()
        XCTAssertTrue(app.staticTexts["No people"].waitForExistence(timeout: 30))
        audit("no-people")
        app.buttons["Add a person"].tap()
        XCTAssertTrue(app.textFields["Name"].waitForExistence(timeout: 30))
        audit("own-name")
        giveOwnName()
        allowCamera()
        audit("person-scan")
        reach(app.buttons["Show my code"]).tap()
        XCTAssertTrue(app.staticTexts["Scan with Bound on their phone"].waitForExistence(timeout: 30))
        audit("person-code")
        // With large text it's behind "Cancel" at first, which counts as within reach.
        let digitsButton = app.buttons["Use a code instead"]
        if digitsButton.frame.maxY > app.buttons["Cancel"].frame.minY { app.swipeUp() }
        digitsButton.tap()
        let sam = try OtherDevice(person: "Sam"), other = try OtherDevice(person: "Sam")
        defer { sam.stop(); other.stop() }
        let digits = shownDigits()
        XCTAssertTrue(app.staticTexts["digits"].isHittable)
        audit("person-digits")
        try sam.type(digits)
        XCTAssertTrue(app.staticTexts["Add Sam?"].waitForExistence(timeout: 30))
        audit("person-ask")
        app.buttons["Add"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.buttons["Done"].waitForExistence(timeout: 30))
        audit("person-added")
        app.buttons["Done"].tap()

        app.buttons["Add a person"].tap()
        try type(other.showDigitsToPerson())
        XCTAssertTrue(app.buttons["Add"].waitForExistence(timeout: 30))
        app.buttons["Add"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.buttons["Keep both"].waitForExistence(timeout: 30))
        audit("person-replaced")
        app.buttons["Keep both"].tap()
        let named = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Sam, Added '")).firstMatch
        XCTAssertTrue(named.waitForExistence(timeout: 30))
        audit("people")
        named.tap()
        XCTAssertTrue(app.buttons["Name, Sam"].waitForExistence(timeout: 30))
        audit("person")
        app.buttons["Name, Sam"].tap()
        XCTAssertTrue(app.buttons["Save"].waitForExistence(timeout: 30))
        audit("person-name")
        app.navigationBars.buttons.firstMatch.tap()
        app.navigationBars.buttons.firstMatch.tap()

        XCTAssertTrue(app.buttons["Add a person"].waitForExistence(timeout: 30))
        app.buttons["Add a person"].tap()
        let wrong = try sam.showDigitsToPerson()
        type(wrong.dropLast() + (wrong.last == "0" ? "1" : "0"))
        XCTAssertTrue(app.staticTexts["Wrong code"].waitForExistence(timeout: 30))
        audit("warning")

        // Four more, and no typed code is taken any more.
        for _ in 0..<4 {
            reach(app.buttons["Start again"]).tap()
            reach(app.buttons["Cancel"]).tap()
            XCTAssertTrue(app.buttons["Add a person"].waitForExistence(timeout: 30))
            app.buttons["Add a person"].tap()
            let wrong = try sam.showDigitsToPerson()
            type(wrong.dropLast() + (wrong.last == "0" ? "1" : "0"))
            XCTAssertTrue(app.staticTexts["Wrong code"].waitForExistence(timeout: 30))
        }
        reach(app.buttons["Start again"]).tap()
        reach(app.buttons["Cancel"]).tap()
        XCTAssertTrue(app.buttons["Add a person"].waitForExistence(timeout: 30))
        app.buttons["Add a person"].tap()
        try type(sam.showDigitsToPerson())
        XCTAssertTrue(app.staticTexts["Not added, too many wrong codes"].waitForExistence(timeout: 30))
        audit("too-many-codes")
        XCTAssertEqual(problems, [])
    }

    private func visitScreens() throws {
        app.launch()
        XCTAssertTrue(app.buttons["Set up"].waitForExistence(timeout: 30))
        audit("welcome")
        createIdentity()
        audit("words")
        app.buttons["Later"].tap()
        XCTAssertTrue(app.staticTexts["No devices"].waitForExistence(timeout: 30))
        audit("no-devices")
        let mac = try OtherDevice()
        defer { mac.stop() }
        try add(mac, "My Mac")
        audit("home")
        app.tabBars.buttons["History"].tap()
        audit("history")
        app.tabBars.buttons["You"].tap()
        XCTAssertTrue(row("My Mac").waitForExistence(timeout: 30))
        audit("you")
        reach(row("My Mac")).tap()
        XCTAssertTrue(app.switches["Can send"].firstMatch.waitForExistence(timeout: 30))
        audit("device")
        app.navigationBars.buttons.firstMatch.tap()
        reach(app.buttons["Settings"]).tap()
        XCTAssertTrue(app.switches["Debug logging"].firstMatch.waitForExistence(timeout: 30))
        audit("settings")

        try mac.meetOthers()
        wait(for: "keys to encrypt files with") { mac.hasPrekeys }
        let file = URL.temporaryDirectory.appending(path: "Lease \(UUID().uuidString.prefix(6)).pdf")
        try Data(count: 1000).write(to: file)
        defer { try? FileManager.default.removeItem(at: file) }
        _ = try mac.send(file, mediaType: "application/pdf")
        app.tabBars.buttons["Home"].tap()
        let save = app.buttons["Save \(file.lastPathComponent)"]
        XCTAssertTrue(save.waitForExistence(timeout: 30))
        audit("waiting")
        reach(save).tap()
        let received = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@ AND label CONTAINS 'Received'", file.lastPathComponent)).firstMatch
        XCTAssertTrue(received.waitForExistence(timeout: 30))
        reach(received).tap()
        XCTAssertTrue(app.buttons["Open in Files"].waitForExistence(timeout: 30))
        audit("received")
        XCTAssertEqual(problems, [])
    }

    /// With large text, less fits on the screen.
    private func reach(_ element: XCUIElement) -> XCUIElement {
        for _ in 0..<6 where !element.isHittable { app.swipeUp() }
        return element
    }

    private func audit(_ screen: String) {
        capture("a-\(screen)\(app.launchArguments.isEmpty ? "" : "-large")")
        do {
            // With large text, some of it is behind the buttons at the bottom, which counts as poor
            // contrast. The colours are the same at every size.
            let isLarge = !app.launchArguments.isEmpty, tabs = app.tabBars.firstMatch
            var covered: [String?] = []
            try app.performAccessibilityAudit(for: isLarge ? .all.subtracting(.contrast) : .all) { issue in
                // A button that can't be used yet is meant to look faint.
                if issue.auditType == .contrast, issue.element?.isEnabled == false { return true }
                // The last rows of a long screen can be behind the tabs or fade just above them, where contrast
                // is measured in vain. They get another look below.
                if issue.auditType == .contrast, tabs.exists, tabs.isHittable {
                    // Sometimes it isn't said what a covered row is.
                    guard let element = issue.element else {
                        covered.append(nil)
                        return true
                    }
                    if element.frame.maxY > tabs.frame.minY - 40, !tabs.buttons[element.label].exists {
                        covered.append(element.label)
                        return true
                    }
                }
                // Some problems name no element, so only the picture shows where they are.
                let picture = XCTAttachment(screenshot: self.app.screenshot())
                picture.lifetime = .keepAlways
                self.add(picture)
                self.problems.append("\(screen): \(issue.compactDescription) \(issue.element?.label ?? issue.detailedDescription)")
                // All of them are reported at the end.
                return true
            }
            guard !covered.isEmpty else { return }
            app.swipeUp()
            try app.performAccessibilityAudit(for: .contrast) { issue in
                if covered.contains(issue.element?.label), issue.element?.isEnabled != false {
                    self.problems.append("\(screen), scrolled up: \(issue.compactDescription) \(issue.element?.label ?? issue.detailedDescription)")
                }
                return true
            }
            app.swipeDown()
        } catch {
            problems.append("\(screen): \(error)")
        }
    }
}
