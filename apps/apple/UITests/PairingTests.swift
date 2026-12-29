import XCTest

/// Pairs the app with `OtherDevice` over this computer's own network.
@MainActor
final class PairingTests: AppTestCase {
    func testAddADevice() throws {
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

        XCTAssertTrue(app.staticTexts["My Mac, Software keys"].waitForExistence(timeout: 30))
        capture("23-added")
        wait(for: "the other device to finish") { mac.finished }

        // It's still there after a restart.
        app.terminate()
        app.launch()
        XCTAssertTrue(app.staticTexts["My Mac, Software keys"].waitForExistence(timeout: 10))
    }

    func testJoinAnotherDevice() throws {
        let mac = try OtherDevice(setUpAs: "My Mac")
        defer { mac.stop() }
        app.launch()
        app.buttons["Add this iPhone"].tap()
        let name = app.textFields["Name"]
        XCTAssertTrue(name.waitForExistence(timeout: 5))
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
        XCTAssertTrue(app.staticTexts["My Mac, Software keys"].waitForExistence(timeout: 5))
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
        XCTAssertTrue(app.staticTexts["No devices"].waitForExistence(timeout: 5))
    }

    private func openScanner() {
        app.buttons["Add a device"].tap()
        allowCamera()
    }

    private func allowCamera() {
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Allow"].firstMatch
        XCTAssertTrue(allow.waitForExistence(timeout: 30))
        allow.tap()
        XCTAssertTrue(app.buttons["Enter code"].waitForExistence(timeout: 5))
    }

    private func type(_ digits: some StringProtocol) {
        app.buttons["Enter code"].tap()
        let field = app.textFields["Code, 8 digits"]
        XCTAssertTrue(field.waitForExistence(timeout: 5))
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
