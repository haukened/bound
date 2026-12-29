import XCTest

@MainActor
final class SetupTests: XCTestCase {
    private let app = XCUIApplication()

    override func setUp() async throws {
        continueAfterFailure = false
        app.launchEnvironment["BOUND_PROFILE"] = UUID().uuidString
    }

    func testSetUpAndSaveTheRecoveryKey() {
        createIdentity()
        let words = shownWords()
        XCTAssertFalse(words.contains(""))

        app.buttons["Continue"].tap()
        let fields = app.textFields
        XCTAssertTrue(fields.element(boundBy: 2).waitForExistence(timeout: 5))
        capture("4-check")
        let asked = (0..<3).map { Int(fields.element(boundBy: $0).label.dropFirst("Word ".count))! }

        fill([words[asked[0] - 1], "wrong", words[asked[2] - 1]])
        app.buttons["Continue"].tap()
        XCTAssertTrue(app.staticTexts["Wrong word"].waitForExistence(timeout: 5))
        capture("5-wrong")

        // A mistake can be corrected. Capitals and spaces don't matter.
        let second = fields["Word \(asked[1]), Wrong word"]
        second.tap()
        second.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 5) + words[asked[1] - 1].uppercased() + " ")
        app.buttons["Continue"].tap()

        XCTAssertTrue(app.staticTexts["No devices"].waitForExistence(timeout: 5))
        capture("6-home")
        app.tabBars.buttons["You"].tap()
        XCTAssertTrue(app.staticTexts["This iPhone"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Recovery key, Saved"].exists || app.staticTexts["Saved"].exists)
        capture("7-you")
    }

    func testLaterKeepsAReminderAndSurvivesARestart() {
        createIdentity()
        let words = shownWords()
        app.buttons["Later"].tap()
        XCTAssertTrue(app.buttons["Recovery key not saved"].waitForExistence(timeout: 5))
        capture("8-later")

        app.terminate()
        app.launch()
        let reminder = app.buttons["Recovery key not saved"]
        XCTAssertTrue(reminder.waitForExistence(timeout: 10))
        reminder.tap()
        confirmIfAsked()
        XCTAssertTrue(app.staticTexts["Recovery key"].waitForExistence(timeout: 10))
        XCTAssertEqual(shownWords(), words)
    }

    func testANameIsNeeded() {
        app.launch()
        app.buttons["Set up"].tap()
        let name = app.textFields["Name"]
        XCTAssertTrue(name.waitForExistence(timeout: 5))
        name.tap()
        name.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 12))
        XCTAssertFalse(app.buttons["Continue"].isEnabled)
    }

    private func createIdentity() {
        app.launch()
        XCTAssertTrue(app.buttons["Set up"].waitForExistence(timeout: 10))
        capture("1-welcome")
        app.buttons["Set up"].tap()
        XCTAssertTrue(app.textFields["Name"].waitForExistence(timeout: 5))
        capture("2-name")
        app.buttons["Continue"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.staticTexts["Recovery key"].waitForExistence(timeout: 10))
        capture("3-words")
    }

    /// The simulator shows the system's passcode screen, and accepts any passcode.
    private func confirmIfAsked() {
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let passcode = springboard.secureTextFields.firstMatch
        if passcode.waitForExistence(timeout: 3) {
            capture("passcode")
            passcode.typeText("1\n")
        }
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

    /// Saves a screenshot for a person to look at, if `TEST_RUNNER_SCREENSHOTS` names a folder.
    private func capture(_ name: String) {
        guard let folder = ProcessInfo.processInfo.environment["SCREENSHOTS"] else { return }
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(filePath: folder).appending(path: "\(name).png"))
    }
}
