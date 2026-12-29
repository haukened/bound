import XCTest

/// Pairs the app with `OtherDevice` over this computer's own network.
@MainActor
final class PairingTests: AppTestCase {
    func testAddThenRemoveADevice() throws {
        createIdentity()
        app.buttons["Later"].tap()
        let mac = try OtherDevice()
        defer { mac.stop() }

        openScanner()
        capture("20-scan")
        try type(mac.showDigits())
        XCTAssertTrue(app.staticTexts["Add My Mac?"].waitForExistence(timeout: 30))
        capture("22-approve")
        app.buttons["Add"].tap()
        confirmIfAsked()

        XCTAssertTrue(row("My Mac").waitForExistence(timeout: 30))
        capture("23-added")
        wait(for: "the other device to finish") { mac.finished }

        // From now on they find each other by themselves.
        try mac.meetOthers()
        XCTAssertTrue(app.buttons["My Mac, Software keys, Nearby"].waitForExistence(timeout: 30))
        wait(for: "the other device to find this one") { mac.isNearAnother }
        wait(for: "keys to encrypt files with") { mac.hasPrekeys }
        capture("29-nearby")

        // It's still there after a restart.
        app.terminate()
        app.launch()
        XCTAssertTrue(row("My Mac").waitForExistence(timeout: 30))

        // Backing out keeps it. Removing it lasts.
        app.tabBars.buttons["You"].tap()
        row("My Mac").tap()
        XCTAssertTrue(app.buttons["Remove"].waitForExistence(timeout: 30))
        capture("30-device")
        app.buttons["Remove"].tap()
        XCTAssertTrue(app.alerts["Remove My Mac?"].waitForExistence(timeout: 30))
        capture("31-remove")
        app.alerts.buttons["Cancel"].tap()
        app.buttons["Remove"].tap()
        app.alerts.buttons["Remove"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.staticTexts["This iPhone, Software keys"].waitForExistence(timeout: 30) || app.staticTexts["This iPhone"].exists)
        XCTAssertFalse(row("My Mac").exists)
        wait(for: "the other device to hear about it") { mac.isRemoved }
        capture("32-removed")
        app.terminate()
        app.launch()
        XCTAssertTrue(app.staticTexts["No devices"].waitForExistence(timeout: 30))
    }

    func testBeingRemovedByAnotherDevice() throws {
        createIdentity()
        app.buttons["Later"].tap()
        let mac = try OtherDevice()
        defer { mac.stop() }
        openScanner()
        try type(mac.showDigits())
        XCTAssertTrue(app.buttons["Add"].waitForExistence(timeout: 30))
        app.buttons["Add"].tap()
        confirmIfAsked()
        wait(for: "the other device to finish") { mac.finished }

        try mac.meetOthers()
        XCTAssertTrue(app.buttons["My Mac, Software keys, Nearby"].waitForExistence(timeout: 30))
        try mac.removeOther()
        XCTAssertTrue(app.staticTexts["This iPhone was removed"].waitForExistence(timeout: 30))
        capture("33-was-removed")
        app.buttons["Start again"].tap()
        XCTAssertTrue(app.buttons["Set up"].waitForExistence(timeout: 30))
    }

    func testChangesMadeApartAreSettledWithTheRecoveryKey() throws {
        createIdentity()
        let words = shownWords()
        app.buttons["Later"].tap()
        let (mac, tablet) = try (OtherDevice(), OtherDevice())
        defer { mac.stop(); tablet.stop() }
        try add(mac, "My Mac")

        // Neither hears of the other's change.
        try mac.load()
        try mac.removeOther()
        app.tabBars.buttons["You"].tap()
        try add(tablet, "Tablet")
        try mac.meetOthers()

        let paused = app.buttons["Sending paused, Devices changed twice"]
        XCTAssertTrue(paused.waitForExistence(timeout: 30))
        // The Mac removed this iPhone, so nothing it says can pause the Mac.
        XCTAssertFalse(mac.isInConflict)
        capture("34-paused")
        paused.tap()
        let ours = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Added Tablet, On this iPhone'")).firstMatch
        XCTAssertTrue(ours.waitForExistence(timeout: 30))
        capture("35-conflict")
        XCTAssertTrue(app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Removed ' AND label CONTAINS ', On My Mac, '")).firstMatch.exists)
        XCTAssertFalse(app.buttons["Keep this one"].isEnabled)
        ours.tap()
        wait(for: "the choice to show") { ours.isSelected }
        capture("35-chosen")
        app.buttons["Keep this one"].tap()

        let field = app.descendants(matching: .any)["Recovery key"].firstMatch
        XCTAssertTrue(app.staticTexts["Enter your 24 words"].waitForExistence(timeout: 30))
        field.tap()
        field.typeText((["wrong"] + words.dropFirst()).joined(separator: " "))
        app.buttons["Continue"].tap()
        XCTAssertTrue(app.staticTexts["Wrong words"].waitForExistence(timeout: 30))
        let wrong = app.descendants(matching: .any)["Recovery key, Wrong words"].firstMatch
        wrong.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 250) + words.joined(separator: " "))
        capture("36-conflict-key")
        app.buttons["Continue"].tap()

        let isBack = row("Tablet").waitForExistence(timeout: 30)
        capture("37-settled")
        XCTAssertTrue(isBack)
        XCTAssertFalse(paused.exists)
        wait(for: "the other device to keep the same") { mac.deviceCount == 3 }
    }

    private func add(_ device: OtherDevice, _ name: String) throws {
        app.buttons["Add a device"].tap()
        if name == "My Mac" { allowCamera() }
        XCTAssertTrue(app.buttons["Enter code"].waitForExistence(timeout: 30))
        try type(device.showDigits(name: name))
        XCTAssertTrue(app.buttons["Add"].waitForExistence(timeout: 30))
        app.buttons["Add"].tap()
        confirmIfAsked()
        XCTAssertTrue(row(name).waitForExistence(timeout: 30))
        wait(for: "\(name) to finish") { device.finished }
    }

    func testJoinAnotherDevice() throws {
        let mac = try OtherDevice(setUpAs: "My Mac")
        defer { mac.stop() }
        app.launch()
        app.buttons["Add this iPhone"].tap()
        let name = app.textFields["Name"]
        XCTAssertTrue(name.waitForExistence(timeout: 30))
        app.buttons["Continue"].tap()

        allowCamera()
        try type(mac.showDigits())
        // Typing the code already said yes on this side.
        confirmIfAsked()

        XCTAssertTrue(app.tabBars.buttons["You"].waitForExistence(timeout: 30))
        wait(for: "the other device to finish") { mac.finished }
        XCTAssertNotNil(mac.askedAbout)
        capture("24-home")
        app.tabBars.buttons["You"].tap()
        XCTAssertTrue(row("My Mac").waitForExistence(timeout: 30))
        capture("25-joined")
    }

    func testAWrongCodeAddsNothing() throws {
        createIdentity()
        app.buttons["Later"].tap()
        let mac = try OtherDevice()
        defer { mac.stop() }

        openScanner()
        let digits = try mac.showDigits()
        // The first two digits say which device it is, so only the last one is wrong.
        type(digits.dropLast() + (digits.last == "0" ? "1" : "0"))
        XCTAssertTrue(app.staticTexts["Not added, wrong code"].waitForExistence(timeout: 30))
        capture("26-wrong")
        wait(for: "the other device to stop") { mac.ending == .wrongCode }

        app.buttons["Close"].tap()
        XCTAssertTrue(app.staticTexts["No devices"].waitForExistence(timeout: 30))
    }

    /// A device that can be opened, and says how its keys are kept.
    private func row(_ name: String) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "\(name), Software keys")).firstMatch
    }

    private func openScanner() {
        app.buttons["Add a device"].tap()
        allowCamera()
    }

    private func allowCamera() {
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Allow"].firstMatch
        XCTAssertTrue(allow.waitForExistence(timeout: 30))
        allow.tap()
        XCTAssertTrue(app.buttons["Enter code"].waitForExistence(timeout: 30))
    }

    private func type(_ digits: some StringProtocol) {
        app.buttons["Enter code"].tap()
        let field = app.textFields["Code, 8 digits"]
        XCTAssertTrue(field.waitForExistence(timeout: 30))
        field.typeText(String(digits.prefix(5)))
        capture("21-type")
        field.typeText(String(digits.dropFirst(5)))
    }

    private func wait(for what: String, _ isDone: @escaping () -> Bool) {
        let done = expectation(for: NSPredicate { _, _ in isDone() }, evaluatedWith: nil)
        done.expectationDescription = what
        wait(for: [done], timeout: 30)
    }
}
