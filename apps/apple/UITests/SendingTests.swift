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

    /// Home, below the sheet, has a button with the same name.
    private func send() {
        app.buttons.matching(identifier: "Send").allElementsBoundByIndex.last { $0.isHittable }!.tap()
    }

    /// Opens "Send to" with the newest photo.
    private func pickPhoto() {
        app.buttons["Send"].tap()
        XCTAssertTrue(app.buttons["Photo"].waitForExistence(timeout: 30))
        app.buttons["Photo"].tap()
        let photo = app.images.matching(identifier: "PXGGridLayout-Info").firstMatch
        XCTAssertTrue(photo.waitForExistence(timeout: 30))
        photo.tap()
        XCTAssertTrue(app.staticTexts["Send to"].waitForExistence(timeout: 30))
    }
}
