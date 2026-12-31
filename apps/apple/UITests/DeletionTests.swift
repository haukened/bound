import XCTest

/// Uses the relay that `with-relay.sh` starts.
@MainActor
final class DeletionTests: AppTestCase {
    /// The relay is offline at first, and Bound is closed before it's back.
    func testDeleteTheIdentity() throws {
        let code = try relayCode(3)
        let relay = try SlowRelay(to: ProcessInfo.processInfo.environment["BOUND_TEST_RELAY"]!)
        app.launchEnvironment["BOUND_TEST_RELAY"] = relay.address
        let mac = try pairWithMac()
        defer { mac.stop(); relay.stop() }
        add(relay: code, to: mac)
        app.tabBars.buttons["You"].tap()
        XCTAssertTrue(app.buttons["Relay, Online"].waitForExistence(timeout: 60))
        try mac.useOnlyRelay()
        wait(for: "the Mac to reach the relay") { mac.isOnline }

        relay.turn(off: true)
        openDeletion()
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Your other devices, '")).firstMatch.exists)
        capture("150-delete")
        app.buttons["Delete"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.staticTexts["Not deleted yet"].waitForExistence(timeout: 60))
        XCTAssertTrue(app.staticTexts["relay.example, Offline"].exists)
        capture("151-not-deleted")

        app.terminate()
        relay.turn(off: false)
        app.launch()
        XCTAssertTrue(app.staticTexts["It didn't finish."].waitForExistence(timeout: 30))
        capture("152-interrupted")
        app.buttons["Try again"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.buttons["Set up"].waitForExistence(timeout: 60))
        capture("153-new")
        // The Mac hears of it at its next try.
        mac.leaveRelays()
        try mac.useRelays()
        wait(for: "the Mac to hear") { mac.isForgotten }

        app.terminate()
        createIdentity()
        app.buttons["Later"].tap()
        XCTAssertTrue(app.staticTexts["No devices"].waitForExistence(timeout: 30))
        app.tabBars.buttons["History"].tap()
        XCTAssertTrue(app.staticTexts["No files"].waitForExistence(timeout: 30))
    }

    /// Without a relay, there's nobody to ask.
    func testDeleteWithoutARelay() {
        createIdentity()
        app.buttons["Later"].tap()
        openDeletion()
        XCTAssertFalse(app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'At your relay'")).firstMatch.exists)
        app.buttons["Delete"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.buttons["Set up"].waitForExistence(timeout: 30))
        app.terminate()
        app.launch()
        XCTAssertTrue(app.buttons["Set up"].waitForExistence(timeout: 30))
    }

    /// The owner doesn't want to wait for the relay.
    func testDeleteOnlyHere() throws {
        let code = try relayCode(6)
        let relay = try SlowRelay(to: ProcessInfo.processInfo.environment["BOUND_TEST_RELAY"]!)
        app.launchEnvironment["BOUND_TEST_RELAY"] = relay.address
        let mac = try pairWithMac()
        defer { mac.stop(); relay.stop() }
        add(relay: code, to: mac)
        app.tabBars.buttons["You"].tap()
        XCTAssertTrue(app.buttons["Relay, Online"].waitForExistence(timeout: 60))
        relay.turn(off: true)
        openDeletion()
        app.buttons["Delete"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.buttons["Delete only on this iPhone"].waitForExistence(timeout: 60))
        app.buttons["Delete only on this iPhone"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.buttons["Set up"].waitForExistence(timeout: 30))
        try mac.useOnlyRelay()
        wait(for: "the Mac to still have the relay") { mac.isOnline }
    }

    private func openDeletion() {
        app.tabBars.buttons["You"].tap()
        app.buttons["Settings"].tap()
        let delete = app.buttons["Delete my identity"]
        XCTAssertTrue(delete.waitForExistence(timeout: 30))
        for _ in 0..<4 where !delete.isHittable { app.swipeUp() }
        delete.tap()
        XCTAssertTrue(app.staticTexts["Delete your identity?"].waitForExistence(timeout: 30))
    }
}
