import XCTest

/// Files for any of the owner's devices, among this iPhone, a Mac and a tablet.
@MainActor
final class AnyDeviceTests: AppTestCase {
    func testSendAndReceive() throws {
        let (mac, tablet) = try pairWithMacAndTablet()
        defer { for device in [mac, tablet] { device.stop() } }

        pickPhoto()
        let any = app.buttons["Any of my devices, Save it on the one you want"].firstMatch
        XCTAssertTrue(any.waitForExistence(timeout: 30))
        XCTAssertFalse(any.isSelected)
        any.tap()
        XCTAssertTrue(any.isSelected)
        capture("150-send-to")
        send()
        wait(for: "both to ask") { [mac, tablet].allSatisfy { $0.files.first?.status == .waiting } }
        try tablet.accept(tablet.files[0])
        XCTAssertTrue(app.staticTexts["Delivered"].waitForExistence(timeout: 30))
        XCTAssertTrue(app.staticTexts["Saved on Tablet"].waitForExistence(timeout: 30))
        capture("151-delivered")
        wait(for: "the Mac to hear") { mac.files.first?.elsewhere?.state == .saved }
        app.buttons["Done"].tap()

        // It asks here too, though all else is saved by itself.
        app.tabBars.buttons["You"].tap()
        app.buttons["Settings"].tap()
        app.switches["Save automatically"].firstMatch.switches.firstMatch.tap()
        app.tabBars.buttons["Home"].tap()
        let tag = UUID().uuidString.prefix(6), folder = URL.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let files = ["One", "Two"].map { folder.appending(path: "\($0) \(tag).pdf") }
        for file in files {
            try Data(count: 500_000).write(to: file)
            _ = try mac.sendToAny(file, mediaType: "application/pdf")
            XCTAssertTrue(app.buttons["Save \(file.lastPathComponent)"].waitForExistence(timeout: 30))
        }
        capture("152-asks")
        app.buttons["Save \(files[0].lastPathComponent)"].tap()
        wait(for: "delivery") { mac.files.first { $0.name == files[0].lastPathComponent }?.status == .delivered }
        wait(for: "the tablet to hear of the second") { tablet.files.contains { $0.name == files[1].lastPathComponent && $0.status == .waiting } }
        try tablet.accept(tablet.files.first { $0.name == files[1].lastPathComponent }!)
        let taken = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "\(files[1].lastPathComponent), Saved on Tablet")).firstMatch
        XCTAssertTrue(taken.waitForExistence(timeout: 30))
        XCTAssertFalse(app.staticTexts["Waiting"].exists)
        capture("153-elsewhere")
    }
}
