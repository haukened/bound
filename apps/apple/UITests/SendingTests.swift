import XCTest

/// Sends photos from the simulator's library to `OtherDevice`.
@MainActor
final class SendingTests: AppTestCase {
    func testSendAPhoto() throws {
        let mac = try pairWithMac()
        defer { mac.stop() }

        pickPhoto()
        capture("40-send-to")
        send()
        wait(for: "the offer") { mac.files.first?.status == .waiting }
        capture("41-sending")
        let file = mac.files[0]
        try mac.accept(file)
        XCTAssertTrue(app.staticTexts["Delivered"].waitForExistence(timeout: 30))
        capture("42-delivered")
        // The core has checked it against the hash that this app signed.
        XCTAssertEqual(mac.content(of: file.name).map { UInt64($0.count) }, file.size)
        app.buttons["Done"].tap()
        capture("43-home")

        // One that the other device turns down.
        pickPhoto()
        send()
        wait(for: "the second offer") { mac.files.contains { $0.status == .waiting } }
        try mac.decline(mac.files.first { $0.status == .waiting }!)
        XCTAssertTrue(app.staticTexts["Not delivered, declined"].waitForExistence(timeout: 30))
        app.buttons["Done"].tap()

        // One that can't go yet, and that the owner takes back.
        mac.stop()
        XCTAssertTrue(app.buttons["My Mac, Software keys"].waitForExistence(timeout: 30))
        pickPhoto()
        send()
        XCTAssertTrue(app.staticTexts["Not sent, My Mac not nearby"].waitForExistence(timeout: 30))
        capture("44-not-nearby")
        app.buttons["Cancel"].tap()
        XCTAssertTrue(app.staticTexts["Cancelled"].waitForExistence(timeout: 30))
        app.buttons["Done"].tap()

        app.tabBars.buttons["History"].tap()
        XCTAssertTrue(app.staticTexts["Today"].waitForExistence(timeout: 30))
        capture("45-history")

        // Off the first screen, for good, but not out of History.
        app.tabBars.buttons["Home"].tap()
        capture("45-recent")
        app.buttons["Clear"].tap()
        XCTAssertTrue(app.staticTexts["Recent"].waitForNonExistence(timeout: 30))
        capture("45-cleared")
        app.terminate()
        app.launch()
        XCTAssertTrue(app.buttons["Send"].waitForExistence(timeout: 30))
        XCTAssertFalse(app.staticTexts["Recent"].exists)
        app.tabBars.buttons["History"].tap()
        XCTAssertTrue(app.staticTexts["Today"].waitForExistence(timeout: 30))
    }

    /// The time of a file runs out before the other device is near.
    func testSendAgain() throws {
        let mac = try pairWithMac()
        mac.stop()
        XCTAssertTrue(app.buttons["My Mac, Software keys"].waitForExistence(timeout: 30))
        pickPhoto()
        send()
        XCTAssertTrue(app.staticTexts["Not sent, My Mac not nearby"].waitForExistence(timeout: 30))

        app.terminate()
        app.launchEnvironment["BOUND_TEST_LATER"] = "\(8 * 86400)"
        app.launch()
        let expired = app.buttons.matching(NSPredicate(format: "label CONTAINS 'Not delivered, expired'")).firstMatch
        XCTAssertTrue(expired.waitForExistence(timeout: 30))
        expired.tap()
        XCTAssertTrue(app.staticTexts["Choose the file again. Bound didn't keep a copy."].waitForExistence(timeout: 30))
        capture("49-expired")
        pickPhoto(with: "Send again")
        // The same device is chosen already.
        XCTAssertTrue(app.staticTexts["Send to"].waitForExistence(timeout: 30))
        send()
        XCTAssertTrue(app.staticTexts["Not sent, My Mac not nearby"].waitForExistence(timeout: 30))
    }

    /// Shares two photos from Photos.
    func testSendFromTheShareSheet() throws {
        let mac = try pairWithMac()
        defer { mac.stop() }
        mac.savesAutomatically = true

        let photos = XCUIApplication(bundleIdentifier: "com.apple.mobileslideshow")
        photos.launch()
        if photos.buttons["Continue"].waitForExistence(timeout: 5) { photos.buttons["Continue"].tap() }
        XCTAssertTrue(photos.buttons["Select"].waitForExistence(timeout: 30))
        photos.buttons["Select"].tap()
        let pictures = photos.images.matching(identifier: "PXGGridLayout-Info")
        pictures.element(boundBy: 0).tap()
        pictures.element(boundBy: 1).tap()
        photos.buttons["Share"].firstMatch.tap()
        let bound = photos.cells["Bound"].firstMatch
        XCTAssertTrue(bound.waitForExistence(timeout: 30))
        capture("46-share")
        bound.tap()
        XCTAssertTrue(photos.staticTexts["2 files"].waitForExistence(timeout: 30))
        capture("47-share-send-to")
        photos.buttons["Send"].tap()
        wait(for: "both files") { mac.files.count { $0.status == .delivered } == 2 }
        XCTAssertTrue(photos.staticTexts["Delivered"].firstMatch.waitForExistence(timeout: 30))
        capture("48-share-sent")
        photos.buttons["Done"].tap()

        // The app knows about them too.
        app.activate()
        XCTAssertTrue(app.staticTexts["Recent"].waitForExistence(timeout: 30))
        photos.terminate()
    }
}
