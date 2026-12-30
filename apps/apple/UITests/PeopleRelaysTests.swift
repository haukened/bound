import XCTest

/// Files to and from a person who is somewhere else. They have a relay of their own.
@MainActor
final class PeopleRelaysTests: AppTestCase {
    private var sam: OtherDevice!
    private var mac: OtherDevice?
    /// Between the iPhone and Sam's relay.
    private var relay: SlowRelay?

    override func tearDown() async throws {
        sam?.stop()
        mac?.stop()
        relay?.stop()
    }

    /// The iPhone has no relay, and Bound isn't open for any longer than it takes to send.
    func testSendToSomebodyFarAway() throws {
        try addSam(theirs: 0)
        pickPhoto(with: "Send a file")
        XCTAssertTrue(app.buttons["Sam"].isSelected)
        capture("120-send-to-far")
        send()
        XCTAssertTrue(app.staticTexts["Sent"].waitForExistence(timeout: 60))
        capture("121-sent-to-far")
        app.terminate()
        wait(for: "the question") { self.sam.files.first?.status == .waiting }
        let photo = sam.files[0]
        try sam.accept(photo)
        wait(for: "the file") { self.sam.content(of: photo.name) != nil && self.sam.files[0].relayCopy == .over }
        XCTAssertEqual(sam.content(of: photo.name).map { UInt64($0.count) }, photo.size)

        app.launch()
        XCTAssertTrue(row("Delivered").waitForExistence(timeout: 30))

        // Bound leaves the screen before anything has gone.
        pickPhoto()
        app.buttons["Sam"].tap()
        send()
        XCUIDevice.shared.press(.home)
        wait(for: "the second question", atMost: 60) { self.sam.files.contains { $0.status == .waiting } }
        try sam.accept(sam.files.first { $0.status == .waiting }!)
        wait(for: "the second file") { self.sam.files.allSatisfy { $0.status == .delivered } }
        app.activate()
        XCTAssertTrue(app.staticTexts["Delivered"].waitForExistence(timeout: 30))
        app.buttons["Done"].tap()

        // Somebody can no longer be sent to, and only a hint says so.
        try sam.remove(sam.people!.people[0].id)
        pickPhoto()
        app.buttons["Sam"].tap()
        send()
        XCTAssertTrue(app.staticTexts["Not sent, no longer available"].waitForExistence(timeout: 30))
        capture("122-gone")
    }

    /// iOS wakes Bound as parts didn't get there, and what's handed over then waits 10 minutes. Once the
    /// owner is back, it goes at once.
    func testUploadsGoOnWhenBoundIsOpened() throws {
        try addSam(theirs: 5, slowly: true)
        let relay = relay!
        relay.loseUploads(2)
        pickPhoto(with: "Send a file")
        send()
        XCUIDevice.shared.press(.home)
        wait(for: "the parts to be lost", atMost: 60) { relay.losesUploads == 0 }
        // The last one takes 12 seconds, and then Bound is awake for up to 20.
        Thread.sleep(forTimeInterval: 40)
        XCTAssertTrue(sam.files.isEmpty)
        app.activate()
        XCTAssertTrue(app.staticTexts["Sent"].waitForExistence(timeout: 30))
        wait(for: "the question") { self.sam.files.first?.status == .waiting }
    }

    /// The share sheet closes at once, and Bound isn't opened.
    func testShareWithSomebodyFarAway() throws {
        try addSam(theirs: 1)
        app.buttons["Done"].tap()
        app.terminate()
        let photos = XCUIApplication(bundleIdentifier: "com.apple.mobileslideshow")
        photos.launch()
        if photos.buttons["Continue"].waitForExistence(timeout: 5) { photos.buttons["Continue"].tap() }
        XCTAssertTrue(photos.buttons["Select"].waitForExistence(timeout: 30))
        photos.buttons["Select"].tap()
        tapPhotos(1, in: photos)
        photos.buttons["Share"].firstMatch.tap()
        let bound = photos.cells["Bound"].firstMatch
        XCTAssertTrue(bound.waitForExistence(timeout: 30))
        bound.tap()
        let row = photos.buttons["Sam"]
        XCTAssertTrue(row.waitForExistence(timeout: 30))
        row.tap()
        photos.buttons["Send"].tap()
        XCTAssertTrue(photos.buttons["Done"].firstMatch.waitForExistence(timeout: 30))
        photos.buttons["Done"].firstMatch.tap()
        XCTAssertTrue(photos.buttons["Done"].firstMatch.waitForNonExistence(timeout: 30))
        photos.terminate()
        wait(for: "the question", atMost: 60) { self.sam.files.first?.status == .waiting && self.sam.files[0].relayCopy == .something }
        try sam.accept(sam.files[0])
        wait(for: "the file") { self.sam.files[0].status == .delivered }
        app.launch()
        XCTAssertTrue(self.row("Delivered").waitForExistence(timeout: 30))
    }

    /// The owner has a Mac and a relay, and only one of the two gets a file. Then both relays are busy.
    func testReceiveFromSomebodyFarAway() throws {
        let own = try relayCode(0)
        let mac = try pairWithMac()
        self.mac = mac
        add(relay: own, to: mac)
        app.tabBars.buttons["You"].tap()
        XCTAssertTrue(app.buttons["Relay, Online"].waitForExistence(timeout: 30))
        try mac.useOnlyRelay()
        sam = try OtherDevice(person: "Sam")
        try add(relay: relayCode(2, isTheirs: true), to: sam)
        openPeople()
        try add(person: sam, "Sam")
        app.buttons["Done"].tap()
        try sam.useRelays()
        // Nothing but the relay is between these two.
        wait(for: "the Mac to have Sam") { mac.people?.people.count == 1 }
        app.tabBars.buttons["Home"].tap()

        let owner = sam.people!.people[0].id, tag = UUID().uuidString.prefix(6)
        let files = try ["Lease", "Plan"].map { name in
            let file = URL.temporaryDirectory.appending(path: "\(name) \(tag).pdf")
            try Data((0..<1_000_000).map { UInt8(truncatingIfNeeded: $0) }).write(to: file)
            _ = try sam.send(file, to: owner, mediaType: "application/pdf")
            return file
        }
        defer { for file in files { try? FileManager.default.removeItem(at: file) } }
        let save = files.map { app.buttons["Save \($0.lastPathComponent)"] }
        XCTAssertTrue(save[0].waitForExistence(timeout: 60) && save[1].waitForExistence(timeout: 30))
        capture("123-from-far")
        wait(for: "the Mac to ask") { mac.files.count { $0.status == .waiting } == 2 }
        try hearOfDownloads(mac)
        try mac.accept(mac.files.first { $0.name == files[0].lastPathComponent }!)
        wait(for: "the Mac to have it") { mac.files.contains { $0.status == .delivered && $0.relayCopy == .over } }
        XCTAssertNotNil(mac.content(of: files[0].lastPathComponent))
        XCTAssertTrue(row("\(files[0].lastPathComponent), Saved on My Mac").waitForExistence(timeout: 30))
        XCTAssertFalse(save[0].exists)
        capture("124-elsewhere")
        save[1].tap()
        wait(for: "Sam to hear of both") { self.sam.files.allSatisfy { $0.status == .delivered } }
        XCTAssertTrue(row("\(files[1].lastPathComponent), Received").waitForExistence(timeout: 30))
        XCTAssertNil(mac.content(of: files[1].lastPathComponent))

        for name in ["My Mac", "Sam"] {
            pickPhoto()
            app.buttons[name].firstMatch.tap()
            send()
            if name == "My Mac" { app.buttons["Done"].tap() }
        }
        XCUIDevice.shared.press(.home)
        wait(for: "both to ask", atMost: 60) { mac.files.contains { $0.status == .waiting } && self.sam.files.contains { !$0.isSending && $0.status == .waiting } }
        try hearOfDownloads(mac)
        try mac.accept(mac.files.first { $0.status == .waiting }!)
        wait(for: "the Mac to have it") { mac.files.allSatisfy { $0.status.isOver } }
        try hearOfDownloads(sam)
        try sam.accept(sam.files.first { !$0.isSending }!)
        wait(for: "Sam to have it") { self.sam.files.allSatisfy { $0.status == .delivered } }
        app.activate()
        XCTAssertTrue(app.staticTexts["Delivered"].waitForExistence(timeout: 30))
    }

    /// Of the devices in this process, only the one that connected last hears from iOS what arrived.
    private func hearOfDownloads(_ device: OtherDevice) throws {
        device.leaveRelays()
        try device.useRelays()
        wait(for: "its relay") { device.isOnline }
    }

    /// Any row that says so, whatever the photo is called.
    override func row(_ text: String) -> XCUIElement { app.buttons.matching(NSPredicate(format: "label CONTAINS %@", text)).firstMatch }

    /// Up to the screen that says so. Sam's relay knows about the owner by then.
    private func addSam(theirs number: Int, slowly: Bool = false) throws {
        let code = try relayCode(number, isTheirs: true)
        if slowly {
            relay = try SlowRelay(to: ProcessInfo.processInfo.environment["BOUND_TEST_THEIR_RELAY"]!)
            app.launchEnvironment["BOUND_TEST_THEIR_RELAY"] = relay!.address
        }
        createIdentity()
        app.buttons["Later"].tap()
        sam = try OtherDevice(person: "Sam")
        add(relay: code, to: sam)
        openPeople()
        try add(person: sam, "Sam")
        try sam.useRelays()
        wait(for: "Sam's relay") { self.sam.isOnline }
    }
}

private extension TransferStatus {
    var isOver: Bool { self != .waiting && self != .accepted }
}
