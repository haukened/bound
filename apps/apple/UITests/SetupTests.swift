import XCTest

@MainActor
final class SetupTests: AppTestCase {
    func testSaveThenReplaceTheRecoveryKey() {
        createIdentity()
        let words = shownWords()
        XCTAssertFalse(words.contains(""))

        app.buttons["Continue"].tap()
        let fields = app.textFields
        XCTAssertTrue(fields.element(boundBy: 2).waitForExistence(timeout: 30))
        capture("4-check")
        let asked = (0..<3).map { Int(fields.element(boundBy: $0).label.dropFirst("Word ".count))! }

        fill([words[asked[0] - 1], other(than: words[asked[1] - 1]), words[asked[2] - 1]])
        app.buttons["Continue"].tap()
        XCTAssertTrue(app.staticTexts["Wrong word"].waitForExistence(timeout: 30))
        capture("5-wrong")

        // A mistake can be corrected. Capitals and spaces don't matter.
        let second = fields["Word \(asked[1]), Wrong word"]
        second.tap()
        second.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 5) + words[asked[1] - 1].uppercased() + " ")
        app.buttons["Continue"].tap()

        XCTAssertTrue(app.staticTexts["No devices"].waitForExistence(timeout: 30))
        capture("6-home")
        app.tabBars.buttons["You"].tap()
        XCTAssertTrue(app.staticTexts["This iPhone"].waitForExistence(timeout: 30))
        let saved = app.buttons["Recovery key, Saved"]
        XCTAssertTrue(saved.exists)
        capture("7-you")

        // The current words are needed to replace them.
        saved.tap()
        let current = app.descendants(matching: .any)["Current 24 words"].firstMatch
        XCTAssertTrue(current.waitForExistence(timeout: 30))
        // Very large text pushes the field below the button.
        if current.frame.midY > app.buttons["Replace"].frame.minY { app.swipeUp() }
        current.tap()
        enter([other(than: words[0])] + words.dropFirst(), into: "Current 24 words")
        app.buttons["Replace"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.staticTexts["Wrong words"].waitForExistence(timeout: 30))
        capture("9-replace")
        let wrong = app.descendants(matching: .any)["Current 24 words, Wrong words"].firstMatch
        XCTAssertTrue(wrong.exists)
        enter(words, into: "Current 24 words")
        app.buttons["Replace"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.staticTexts["Recovery key"].waitForExistence(timeout: 30))
        XCTAssertNotEqual(shownWords(), words)
    }

    func testLaterKeepsAReminderAndSurvivesARestart() {
        createIdentity()
        let words = shownWords()
        app.buttons["Later"].tap()
        XCTAssertTrue(app.buttons["Recovery key not saved"].waitForExistence(timeout: 30))
        capture("8-later")

        app.terminate()
        app.launch()
        let reminder = app.buttons["Recovery key not saved"]
        XCTAssertTrue(reminder.waitForExistence(timeout: 30))
        reminder.tap()
        confirmIfAsked()
        XCTAssertTrue(app.staticTexts["Recovery key"].waitForExistence(timeout: 30))
        XCTAssertEqual(shownWords(), words)
    }

    func testANameIsNeeded() {
        app.launch()
        app.buttons["Set up"].tap()
        let name = app.textFields["Name"]
        XCTAssertTrue(name.waitForExistence(timeout: 30))
        name.tap()
        name.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 12))
        XCTAssertFalse(app.buttons["Continue"].isEnabled)
    }

    func testSettings() throws {
        createIdentity()
        app.buttons["Later"].tap()
        openSettings()
        app.buttons["Files expire after, 7 days"].tap()
        app.buttons["1 day"].tap()
        for page in ["Help", "Privacy policy"] { XCTAssertTrue(app.descendants(matching: .any)[page].firstMatch.exists) }
        XCTAssertFalse(app.buttons["Share log"].exists)
        app.buttons["Licenses"].tap()
        XCTAssertTrue(app.staticTexts["Sparkle, only in the Mac app"].waitForExistence(timeout: 30))
        capture("licenses")
        app.navigationBars.buttons.firstMatch.tap()
        app.switches["Debug logging"].firstMatch.tap()
        XCTAssertTrue(app.buttons["Share log"].waitForExistence(timeout: 30))
        capture("70-settings")

        // It goes on after a restart.
        app.terminate()
        app.launch()
        openSettings()
        XCTAssertTrue(app.buttons["Files expire after, 1 day"].waitForExistence(timeout: 30))
        XCTAssertEqual(app.switches["Debug logging"].firstMatch.value as? String, "1")
        app.buttons["Share log"].tap()
        // The tests have the version of the app.
        let version = try XCTUnwrap(Bundle(for: Self.self).infoDictionary?["CFBundleShortVersionString"] as? String)
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", "Bound \(version) (")).firstMatch.waitForExistence(timeout: 30))
        XCTAssertTrue(app.buttons["Share"].exists)
        capture("71-log")
        app.navigationBars.buttons.firstMatch.tap()
        app.switches["Debug logging"].firstMatch.tap()
        XCTAssertTrue(app.buttons["Share log"].exists, "it can be shared after it was turned off")
        XCTAssertEqual(app.switches["Debug logging"].firstMatch.value as? String, "0")
    }

    private func openSettings() {
        app.tabBars.buttons["You"].tap()
        app.buttons["Settings"].tap()
        XCTAssertTrue(app.staticTexts["Debug logging"].firstMatch.waitForExistence(timeout: 30))
    }

    private func fill(_ answers: [String]) {
        for (index, answer) in answers.enumerated() {
            let field = app.textFields.element(boundBy: index)
            field.tap()
            field.typeText(answer)
        }
    }
}
