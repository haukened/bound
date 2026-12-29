import XCTest

/// Uses the relay that `with-relay.sh` starts.
@MainActor
final class RelayTests: AppTestCase {
    func testAddUseAndRemoveARelay() throws {
        let environment = ProcessInfo.processInfo.environment
        guard let relay = environment["BOUND_TEST_RELAY"], let code = environment["RELAY_CODE"] else {
            throw XCTSkip("Run it with with-relay.sh.")
        }
        app.launchEnvironment["BOUND_TEST_RELAY"] = relay
        createIdentity()

        // Without the recovery key, a relay is of no use after losing every device.
        app.buttons["Later"].tap()
        app.tabBars.buttons["You"].tap()
        let blocked = app.buttons["Add a relay, Save your recovery key first"]
        XCTAssertTrue(blocked.waitForExistence(timeout: 30))
        XCTAssertFalse(blocked.isEnabled)
        capture("60-blocked")
        app.buttons["Recovery key not saved"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.staticTexts["Recovery key"].waitForExistence(timeout: 30))
        saveWords()

        let mac = try OtherDevice()
        let tablet = try OtherDevice()
        defer { mac.stop(); tablet.stop() }
        try add(mac, "My Mac")
        try mac.meetOthers()

        app.tabBars.buttons["You"].tap()
        app.buttons["Add a relay"].tap()
        XCTAssertTrue(app.buttons["Enter code"].waitForExistence(timeout: 30))
        capture("61-scan")
        app.buttons["Enter code"].tap()
        let field = app.descendants(matching: .any)["Code from your relay"].firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 30))
        field.tap()
        field.typeText("hello")
        app.buttons["Continue"].tap()
        XCTAssertTrue(app.staticTexts["Not a code from a relay"].waitForExistence(timeout: 30))
        capture("62-wrong")
        let wrong = app.descendants(matching: .any)["Code from your relay, Not a code from a relay"].firstMatch
        wrong.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 5) + code)
        app.buttons["Continue"].tap()
        XCTAssertTrue(app.staticTexts["Use relay.example?"].waitForExistence(timeout: 30))
        capture("63-confirm")
        app.buttons["Use"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.staticTexts["Relay added"].waitForExistence(timeout: 30))
        XCTAssertTrue(app.buttons["Print"].exists)
        capture("64-added")
        app.buttons["Done"].tap()
        XCTAssertTrue(app.staticTexts["Status, Online"].waitForExistence(timeout: 30))
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Storage, ' AND label ENDSWITH ' of 20 GB'")).firstMatch.waitForExistence(timeout: 30))
        capture("65-relay")

        // The Mac hears of the relay nearby, and of the tablet only through the relay.
        wait(for: "the Mac to hear of the relay") { mac.relayAddress == "relay.example" }
        try mac.useOnlyRelay()
        wait(for: "the Mac to reach the relay") { mac.isOnline }
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssertTrue(app.buttons["Relay, Online"].waitForExistence(timeout: 30))
        capture("66-you")
        try add(tablet, "Tablet")
        wait(for: "the Mac to hear of the tablet") { mac.deviceCount == 3 }

        // A file for the Mac, which is out of reach. The relay takes it, and gives it up again.
        app.tabBars.buttons["Home"].tap()
        pickPhoto()
        app.buttons["My Mac"].firstMatch.tap()
        send()
        XCTAssertTrue(app.staticTexts["Sent"].waitForExistence(timeout: 60))
        capture("68-sent")
        app.buttons["Cancel"].tap()
        XCTAssertTrue(app.staticTexts["Cancelled"].waitForExistence(timeout: 30))
        app.buttons["Done"].tap()

        // Another one stays there.
        pickPhoto()
        app.buttons["My Mac"].firstMatch.tap()
        send()
        XCTAssertTrue(app.staticTexts["Sent"].waitForExistence(timeout: 60))
        app.buttons["Done"].tap()

        app.terminate()
        app.launch()
        app.tabBars.buttons["You"].tap()
        app.buttons["Relay, Online"].tap()
        app.buttons["Remove"].tap()
        XCTAssertTrue(app.alerts["Remove relay.example?"].waitForExistence(timeout: 30))
        XCTAssertTrue(app.alerts.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", "A file you sent hasn't arrived yet.")).firstMatch.exists)
        capture("67-remove")
        app.alerts.buttons["Remove"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.buttons["Enter code"].waitForExistence(timeout: 30))
        // The Mac isn't near, so it hears of this through the relay.
        wait(for: "the Mac to stop using the relay") { mac.relayAddress == nil }
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssertTrue(app.buttons["Add a relay"].waitForExistence(timeout: 30))
        app.tabBars.buttons["Home"].tap()
        let waiting = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS 'Not sent, My Mac not nearby'")).firstMatch
        XCTAssertTrue(waiting.waitForExistence(timeout: 30))
        capture("69-no-relay")
    }
}
