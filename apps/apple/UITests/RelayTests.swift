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
        XCTAssertTrue(app.staticTexts["Add a relay, Save your recovery key first"].waitForExistence(timeout: 30))
        XCTAssertFalse(app.buttons["Add a relay"].exists)
        capture("60-blocked")
        app.buttons["Recovery key not saved"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.staticTexts["Recovery key"].waitForExistence(timeout: 30))
        saveWords(backTo: "You")

        let mac = try OtherDevice()
        let tablet = try OtherDevice()
        defer { mac.stop(); tablet.stop() }
        try add(mac, "My Mac", endsSetup: true)
        try mac.meetOthers()

        // Setting up ends with the relay.
        XCTAssertTrue(app.buttons["Enter code"].waitForExistence(timeout: 30))
        XCTAssertTrue(app.buttons["Skip"].exists)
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
        XCTAssertTrue(row("My Mac").waitForExistence(timeout: 30))
        app.tabBars.buttons["You"].tap()
        XCTAssertTrue(app.buttons["Relay, Online"].waitForExistence(timeout: 30))
        app.buttons["Relay, Online"].tap()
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

    /// A new phone gets the identity back, and removes the lost one.
    func testRecover() throws {
        let environment = ProcessInfo.processInfo.environment
        guard let relay = environment["BOUND_TEST_RELAY"], let code = environment["RECOVERY_RELAY_CODE"] else {
            throw XCTSkip("Run it with with-relay.sh.")
        }
        app.launchEnvironment["BOUND_TEST_RELAY"] = relay
        createIdentity()
        let words = saveWords()
        let mac = try OtherDevice()
        defer { mac.stop() }
        try add(mac, "My Mac", endsSetup: true)
        try mac.meetOthers()
        app.buttons["Enter code"].tap()
        let field = app.descendants(matching: .any)["Code from your relay"].firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 30))
        field.tap()
        field.typeText(code)
        app.buttons["Continue"].tap()
        XCTAssertTrue(app.buttons["Use"].waitForExistence(timeout: 30))
        app.buttons["Use"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.staticTexts["Relay added"].waitForExistence(timeout: 30))
        app.buttons["Done"].tap()
        wait(for: "the Mac to hear of the relay") { mac.relayAddress == "relay.example" }
        app.tabBars.buttons["You"].tap()
        XCTAssertTrue(app.buttons["Relay, Online"].waitForExistence(timeout: 30))
        let lost = mac.others

        app.terminate()
        app.launchEnvironment["BOUND_PROFILE"] = UUID().uuidString
        app.launch()
        XCTAssertTrue(app.buttons["Use recovery key"].waitForExistence(timeout: 30))
        capture("80-welcome")
        app.buttons["Use recovery key"].tap()
        let key = app.textFields["Recovery key"]
        XCTAssertTrue(key.waitForExistence(timeout: 30))
        key.tap()
        enter(Array(repeating: "abandon", count: 24), into: "Recovery key")
        app.buttons["Continue"].tap()
        XCTAssertTrue(app.staticTexts["Wrong words"].waitForExistence(timeout: 30))
        capture("81-wrong-words")
        enter(words, into: "Recovery key")
        app.buttons["Continue"].tap()
        let address = app.textFields["Address"]
        XCTAssertTrue(address.waitForExistence(timeout: 30))
        address.tap()
        address.typeText("relay.example")
        capture("82-address")
        app.buttons["Continue"].tap()
        XCTAssertTrue(app.staticTexts["Name this iPhone"].waitForExistence(timeout: 30))
        app.buttons["Continue"].tap()
        XCTAssertTrue(app.staticTexts["Remove lost devices"].waitForExistence(timeout: 30))
        // The Mac turned up again.
        app.switches["My Mac"].tap()
        capture("83-lost")
        app.buttons["Continue"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.staticTexts["Recovered"].waitForExistence(timeout: 30))
        capture("84-recovered")
        app.buttons["Done"].tap()

        XCTAssertTrue(row("My Mac").waitForExistence(timeout: 30))
        app.tabBars.buttons["You"].tap()
        XCTAssertTrue(app.buttons["Relay, Online"].waitForExistence(timeout: 30))
        XCTAssertTrue(app.buttons["Recovery key, Saved"].exists)
        XCTAssertFalse(row("My iPhone").exists)
        capture("85-you")
        // It was already a pair, and still is once the Mac knows of the change.
        wait(for: "the Mac to hear of the new phone") { mac.others.count == 1 && mac.others != lost }
    }
}
