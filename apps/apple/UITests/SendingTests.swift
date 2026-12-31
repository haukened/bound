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

    /// The share sheet leaves folders to the app.
    func testSendAFolder() throws {
        let mac = try pairWithMac()
        defer { mac.stop() }
        mac.savesAutomatically = true
        let (files, name) = (FileManager.default, "Trip \(UUID().uuidString.prefix(6))")
        let original = try onMyiPhone().appending(path: name), tool = original.appending(path: "Parts/tool").path
        defer { try? files.removeItem(at: original) }
        try files.createDirectory(at: original.appending(path: "Parts"), withIntermediateDirectories: true)
        try Data("#!/bin/sh".utf8).write(to: URL(filePath: tool))
        try files.setAttributes([.posixPermissions: 0o755], ofItemAtPath: tool)
        try files.createSymbolicLink(atPath: original.appending(path: "latest").path, withDestinationPath: "Parts/tool")
        try files.createSymbolicLink(atPath: original.appending(path: "outside").path, withDestinationPath: "/etc")

        app.buttons["Send"].tap()
        XCTAssertTrue(app.buttons["Folder"].waitForExistence(timeout: 30))
        capture("90-send-menu")
        app.buttons["Folder"].tap()
        browse(to: name, in: app).tap()
        Thread.sleep(forTimeInterval: 2)
        capture("91-picker")
        // While the bar above still moves, a tap does nothing.
        for _ in 0..<3 where !app.staticTexts["Send to"].waitForExistence(timeout: 5) { app.buttons["Open"].firstMatch.tap() }
        XCTAssertTrue(app.staticTexts["Send to"].waitForExistence(timeout: 30))
        XCTAssertTrue(app.staticTexts["\(name), 1 file, 9 bytes"].exists || app.staticTexts[name].exists)
        XCTAssertTrue(app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS '1 item will be left out'")).firstMatch.exists)
        capture("92-folder-send-to")
        send()
        XCTAssertTrue(app.staticTexts["Delivered"].waitForExistence(timeout: 30))
        let arrived = mac.place(of: name)
        XCTAssertEqual(try Data(contentsOf: arrived.appending(path: "Parts/tool")), Data("#!/bin/sh".utf8))
        XCTAssertTrue(files.isExecutableFile(atPath: arrived.appending(path: "Parts/tool").path))
        XCTAssertEqual(try files.contentsOfDirectory(atPath: arrived.path).sorted(), ["Parts", "latest"])
        XCTAssertEqual(try files.destinationOfSymbolicLink(atPath: arrived.appending(path: "latest").path), "Parts/tool")
        app.buttons["Done"].tap()

        let filesApp = XCUIApplication(bundleIdentifier: "com.apple.DocumentsApp")
        filesApp.launch()
        browse(to: name, in: filesApp).press(forDuration: 1.5)
        capture("93-files-menu")
        filesApp.buttons["Share"].firstMatch.tap()
        let bound = filesApp.cells["Bound"].firstMatch
        let isOffered = bound.waitForExistence(timeout: 30)
        capture("94-share-folder")
        XCTAssertTrue(isOffered)
        // While it still moves in, a tap does nothing.
        Thread.sleep(forTimeInterval: 2)
        bound.tap()
        let isTold = filesApp.staticTexts["Open Bound to send a folder"].waitForExistence(timeout: 30)
        capture("95-share-refuses")
        XCTAssertTrue(isTold)
        filesApp.buttons["Close"].firstMatch.tap()
        XCTAssertEqual(mac.files.count, 1)
        filesApp.terminate()
    }

    /// Where the Files app keeps what isn't in any app's folder.
    private func onMyiPhone() throws -> URL {
        let groups = URL(filePath: ProcessInfo.processInfo.environment["SIMULATOR_SHARED_RESOURCES_DIRECTORY"]!).appending(path: "Containers/Shared/AppGroup")
        let all = try FileManager.default.contentsOfDirectory(at: groups, includingPropertiesForKeys: nil).map { $0.appending(path: "File Provider Storage") }
        return try XCTUnwrap(all.first { FileManager.default.fileExists(atPath: $0.path) })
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
