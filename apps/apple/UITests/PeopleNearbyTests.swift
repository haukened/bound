import XCTest

/// Sends files to a person and gets some, with `OtherDevice` over this computer's own network.
@MainActor
final class PeopleNearbyTests: AppTestCase {
    private var sam: OtherDevice!

    override func tearDown() async throws { sam?.stop() }

    func testSendToAPerson() throws {
        try addSam()
        XCTAssertTrue(app.staticTexts["Sam added"].exists)
        capture("90-send-a-file")
        try sam.meetOthers()
        pickPhoto(with: "Send a file")
        // Nobody else is there, but only a device is ever chosen already. Here the owner came from Sam.
        let row = app.buttons["Sam, Nearby"]
        XCTAssertTrue(row.waitForExistence(timeout: 30))
        XCTAssertTrue(row.isSelected)
        XCTAssertFalse(app.staticTexts["Devices"].exists)
        capture("91-send-to")
        send()
        wait(for: "the offer") { self.sam.files.first?.status == .waiting }
        capture("92-sending")
        let photo = sam.files[0]
        try sam.accept(photo)
        XCTAssertTrue(app.staticTexts["Delivered"].waitForExistence(timeout: 30))
        XCTAssertTrue(app.staticTexts["To Sam"].exists)
        capture("93-delivered")
        XCTAssertEqual(sam.content(of: photo.name).map { UInt64($0.count) }, photo.size)
        // The screen below has one too.
        app.buttons.matching(identifier: "Done").allElementsBoundByIndex.last { $0.isHittable }!.tap()

        // From Home, where nobody is chosen yet, and to somebody who says no.
        app.tabBars.buttons["Home"].tap()
        XCTAssertTrue(app.staticTexts["Recent"].waitForExistence(timeout: 30))
        capture("94-home")
        pickPhoto()
        XCTAssertTrue(row.waitForExistence(timeout: 30))
        XCTAssertFalse(row.isSelected)
        row.tap()
        send()
        wait(for: "the second offer") { self.sam.files.contains { $0.status == .waiting } }
        try sam.decline(sam.files.first { $0.status == .waiting }!)
        XCTAssertTrue(app.staticTexts["Not delivered, declined"].waitForExistence(timeout: 30))
        app.buttons["Done"].tap()

        // From their own screen, and they're gone.
        app.tabBars.buttons["People"].tap()
        XCTAssertTrue(app.buttons["Sam, Nearby"].waitForExistence(timeout: 30))
        capture("95-people")
        app.buttons["Sam, Nearby"].tap()
        XCTAssertTrue(app.staticTexts["Nearby"].waitForExistence(timeout: 30))
        capture("96-person")
        sam.goAway()
        XCTAssertTrue(app.staticTexts["Last contact: Today"].waitForExistence(timeout: 30))
        pickPhoto()
        XCTAssertTrue(app.buttons["Sam"].isSelected)
        send()
        XCTAssertTrue(app.staticTexts["Not sent, Sam not nearby"].waitForExistence(timeout: 30))
        XCTAssertTrue(app.staticTexts["Sam has no relay. Open Bound near each other."].exists)
        capture("97-not-nearby")
        app.buttons["Done"].tap()
        XCTAssertTrue(app.buttons["Files, 3"].waitForExistence(timeout: 30))
        app.buttons["Files, 3"].tap()
        XCTAssertTrue(app.staticTexts["Today"].waitForExistence(timeout: 30))
        capture("98-files")

        // It goes as soon as they're back.
        try sam.meetOthers()
        wait(for: "the third offer") { self.sam.files.contains { $0.status == .waiting } }
    }

    func testShareWithAPerson() throws {
        try addSam()
        app.buttons["Done"].tap()
        try sam.meetOthers()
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
        let row = photos.buttons["Sam, Nearby"]
        XCTAssertTrue(row.waitForExistence(timeout: 30))
        XCTAssertFalse(photos.buttons["Send"].isEnabled)
        row.tap()
        capture("99-share")
        photos.buttons["Send"].tap()
        wait(for: "the offer") { self.sam.files.first?.status == .waiting }
        try sam.accept(sam.files[0])
        XCTAssertTrue(photos.staticTexts["Delivered"].firstMatch.waitForExistence(timeout: 30))
        photos.buttons["Done"].tap()
        photos.terminate()
    }

    /// Also with "Save automatically", and nothing of theirs is shown before the owner wants it.
    func testAPersonsFileAlwaysAsks() throws {
        try addSam()
        app.buttons["Done"].tap()
        app.tabBars.buttons["You"].tap()
        app.buttons["Settings"].tap()
        let automatic = app.switches["Save automatically"].firstMatch
        XCTAssertTrue(automatic.waitForExistence(timeout: 30))
        automatic.switches.firstMatch.tap()
        XCTAssertEqual(automatic.value as? String, "1")
        XCTAssertTrue(app.staticTexts["Only from your own devices"].exists)
        app.tabBars.buttons["Home"].tap()

        try sam.meetOthers()
        let tag = UUID().uuidString.prefix(6)
        let photo = try write("Photo \(tag).jpg"), lease = try write("Lease \(tag).pdf")
        defer { for file in [photo, lease] { try? FileManager.default.removeItem(at: file) } }
        let owner = sam.people!.people[0].id
        _ = try sam.send(photo, to: owner, mediaType: "image/jpeg", thumbnail: picture)
        XCTAssertTrue(app.buttons["Save \(photo.lastPathComponent)"].waitForExistence(timeout: 30))
        let card = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "\(photo.lastPathComponent), Sam, photo, ")).firstMatch
        XCTAssertTrue(card.exists)
        capture("100-waiting")
        card.tap()
        XCTAssertTrue(app.buttons["Show preview"].waitForExistence(timeout: 30))
        XCTAssertFalse(app.images["Preview"].exists)
        capture("101-covered")
        app.buttons["Show preview"].tap()
        XCTAssertTrue(app.images["Preview"].waitForExistence(timeout: 30))
        capture("102-preview")
        XCTAssertEqual(sam.files[0].status, .waiting, "Saved without asking")
        app.buttons["Decline"].tap()
        wait(for: "the answer") { self.sam.files[0].status == .declined }
        app.navigationBars.buttons.firstMatch.tap()

        _ = try sam.send(lease, to: owner, mediaType: "application/pdf")
        let save = app.buttons["Save \(lease.lastPathComponent)"]
        XCTAssertTrue(save.waitForExistence(timeout: 30))
        save.tap()
        wait(for: "delivery") { self.sam.files.contains { $0.status == .delivered } }

        // Another one waits while they're removed.
        _ = try sam.send(photo, to: owner, mediaType: "image/jpeg")
        XCTAssertTrue(app.buttons["Save \(photo.lastPathComponent)"].waitForExistence(timeout: 30))
        app.tabBars.buttons["People"].tap()
        app.buttons["Sam, Nearby"].tap()
        app.buttons["Remove"].tap()
        let alert = app.alerts["Remove Sam?"]
        XCTAssertTrue(alert.waitForExistence(timeout: 30))
        XCTAssertTrue(alert.staticTexts.matching(NSPredicate(format: "label ENDSWITH '1 file from Sam is waiting and will be gone.'")).firstMatch.exists)
        capture("103-remove")
        alert.buttons["Remove"].tap()
        XCTAssertTrue(app.staticTexts["No people"].waitForExistence(timeout: 30))
        wait(for: "Sam to see nobody") { self.sam.peopleNearby.isEmpty }
        app.tabBars.buttons["Home"].tap()
        XCTAssertTrue(app.staticTexts["Waiting"].waitForNonExistence(timeout: 30))
    }

    func testNotShownToPeopleNearby() throws {
        try addSam()
        app.buttons["Done"].tap()
        try sam.meetOthers()
        XCTAssertTrue(app.buttons["Sam, Nearby"].waitForExistence(timeout: 30))
        wait(for: "Sam to see this iPhone") { !self.sam.peopleNearby.isEmpty }
        app.tabBars.buttons["You"].tap()
        app.buttons["Settings"].tap()
        let shown = app.switches["Show me to people nearby"].firstMatch
        XCTAssertTrue(shown.waitForExistence(timeout: 30))
        XCTAssertEqual(shown.value as? String, "1")
        for _ in 0..<3 where !shown.isHittable { app.swipeUp() }
        shown.switches.firstMatch.tap()
        XCTAssertTrue(app.staticTexts["People can reach you only through your relay."].waitForExistence(timeout: 30))
        capture("104-not-shown")
        wait(for: "Sam to see nobody") { self.sam.peopleNearby.isEmpty }
        app.tabBars.buttons["People"].tap()
        XCTAssertTrue(person("Sam").waitForExistence(timeout: 30))
    }

    private var picture: Data {
        UIGraphicsImageRenderer(size: CGSize(width: 320, height: 240)).image { context in
            UIColor.systemOrange.setFill()
            context.fill(CGRect(x: 0, y: 0, width: 320, height: 240))
        }.jpegData(compressionQuality: 0.8)!
    }

    private func write(_ name: String) throws -> URL {
        let file = URL.temporaryDirectory.appending(path: name)
        try Data((0..<100_000).map { UInt8(truncatingIfNeeded: $0) }).write(to: file)
        return file
    }

    /// Up to the screen that says so.
    private func addSam() throws {
        createIdentity()
        app.buttons["Later"].tap()
        sam = try OtherDevice(person: "Sam")
        openPeople()
        try type(sam.showDigitsToPerson())
        XCTAssertTrue(app.staticTexts["Add Sam?"].waitForExistence(timeout: 30))
        app.buttons["Add"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.buttons["Send a file"].waitForExistence(timeout: 30))
        wait(for: "Sam to finish") { self.sam.finished }
    }
}
