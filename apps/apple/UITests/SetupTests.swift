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

        fill([words[asked[0] - 1], "wrong", words[asked[2] - 1]])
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
        current.typeText((["wrong"] + words.dropFirst()).joined(separator: " "))
        app.buttons["Replace"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.staticTexts["Wrong words"].waitForExistence(timeout: 30))
        capture("9-replace")
        let wrong = app.descendants(matching: .any)["Current 24 words, Wrong words"].firstMatch
        wrong.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 250) + words.joined(separator: " "))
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

    private func shownWords() -> [String] {
        (1...24).map { number in
            let word = app.descendants(matching: .any)["word-\(number)"].firstMatch
            return word.label.components(separatedBy: CharacterSet.lowercaseLetters.inverted).joined()
        }
    }

    private func fill(_ answers: [String]) {
        for (index, answer) in answers.enumerated() {
            let field = app.textFields.element(boundBy: index)
            field.tap()
            field.typeText(answer)
        }
    }
}
