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
        tapPhotos(2, in: photos)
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

    func testAFolderIsNotShared() throws {
        let mac = try pairWithMac()
        defer { mac.stop() }
        let name = "Trip \(UUID().uuidString.prefix(6))", folder = try onMyiPhone().appending(path: name)
        defer { try? FileManager.default.removeItem(at: folder) }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try Data("Hello".utf8).write(to: folder.appending(path: "a.txt"))

        let files = XCUIApplication(bundleIdentifier: "com.apple.DocumentsApp")
        files.launch()
        browse(to: name, in: files).press(forDuration: 1.5)
        files.buttons["Share"].firstMatch.tap()
        let bound = files.cells["Bound"].firstMatch
        XCTAssertTrue(bound.waitForExistence(timeout: 30))
        // While it still moves in, a tap does nothing.
        Thread.sleep(forTimeInterval: 2)
        bound.tap()
        let told = files.staticTexts["Not sent, folders can't be sent"].waitForExistence(timeout: 30)
        if !told { capture("49-share-folder-missing") }
        XCTAssertTrue(told, "Files shows \(files.staticTexts.allElementsBoundByIndex.map(\.label)), Bound still offered: \(bound.exists)")
        capture("49-share-folder")
        files.buttons["Close"].firstMatch.tap()
        XCTAssertEqual(mac.files.count, 0)
        files.terminate()
    }

    /// Where the Files app keeps what isn't in any app's folder.
    private func onMyiPhone() throws -> URL {
        let groups = URL(filePath: ProcessInfo.processInfo.environment["SIMULATOR_SHARED_RESOURCES_DIRECTORY"]!).appending(path: "Containers/Shared/AppGroup")
        let all = try FileManager.default.contentsOfDirectory(at: groups, includingPropertiesForKeys: nil)
        // iCloud Drive and Photos have a folder like this too.
        let local = all.first {
            let about = NSDictionary(contentsOf: $0.appending(path: ".com.apple.mobile_container_manager.metadata.plist"))
            return about?["MCMMetadataIdentifier"] as? String == "group.com.apple.FileProvider.LocalStorage"
        }
        return try XCTUnwrap(local).appending(path: "File Provider Storage")
    }

    /// Finds a folder in the Files app or its picker.
    private func browse(to name: String, in files: XCUIApplication) -> XCUIElement {
        let there = { (name: String) in files.cells.matching(NSPredicate(format: "label CONTAINS %@", name)).firstMatch }
        for _ in 0..<4 where !there(name).waitForExistence(timeout: 5) {
            if there("On My iPhone").exists { there("On My iPhone").tap() } else { files.buttons["Browse"].firstMatch.tap() }
        }
        XCTAssertTrue(there(name).waitForExistence(timeout: 30))
        // While it still moves in, a tap does nothing.
        Thread.sleep(forTimeInterval: 2)
        return there(name)
    }
}
