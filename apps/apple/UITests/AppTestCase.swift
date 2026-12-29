import XCTest

/// Starts each test as a device that isn't set up yet.
@MainActor
class AppTestCase: XCTestCase {
    let app = XCUIApplication()

    override func setUp() async throws {
        continueAfterFailure = false
        app.launchEnvironment["BOUND_PROFILE"] = UUID().uuidString
        // So the question always comes, and a test can wait for it as long as it takes.
        app.resetAuthorizationStatus(for: .camera)
    }

    /// Says what was on screen, since a build server keeps no pictures.
    override func record(_ issue: XCTIssue) {
        var issue = issue
        let texts = app.state == .runningForeground ? app.staticTexts.allElementsBoundByIndex.prefix(12).map { $0.label } : ["(not in front)"]
        let alerts = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.allElementsBoundByIndex.map { $0.label }
        issue.compactDescription += " | On screen: \(texts.joined(separator: " / ")) | Alerts: \(alerts.joined(separator: " / "))"
        super.record(issue)
    }

    func createIdentity() {
        app.launch()
        XCTAssertTrue(app.buttons["Set up"].waitForExistence(timeout: 30))
        capture("1-welcome")
        app.buttons["Set up"].tap()
        XCTAssertTrue(app.textFields["Name"].waitForExistence(timeout: 30))
        capture("2-name")
        app.buttons["Continue"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.staticTexts["Recovery key"].waitForExistence(timeout: 30))
        capture("3-words")
    }

    func shownWords() -> [String] {
        (1...24).map { number in
            let word = app.descendants(matching: .any)["word-\(number)"].firstMatch
            return word.label.components(separatedBy: CharacterSet.lowercaseLetters.inverted).joined()
        }
    }

    /// The simulator shows the system's passcode screen, and accepts any passcode.
    func confirmIfAsked() {
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let passcode = springboard.secureTextFields.firstMatch
        if passcode.waitForExistence(timeout: 20) {
            capture("passcode")
            passcode.typeText("1\n")
        }
    }

    /// Saves a screenshot for a person to look at, if `TEST_RUNNER_SCREENSHOTS` names a folder.
    func capture(_ name: String) {
        guard let folder = ProcessInfo.processInfo.environment["SCREENSHOTS"] else { return }
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(filePath: folder).appending(path: "\(name).png"))
    }
}
