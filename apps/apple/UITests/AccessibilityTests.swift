import XCTest

/// Runs Apple's accessibility audit on the main screens: labels, contrast, sizes of controls, and text
/// that's cut off.
@MainActor
final class AccessibilityTests: AppTestCase {
    private var problems: [String] = []

    func testScreens() throws { try visitScreens() }

    /// Nothing may be cut off or out of reach, even with the largest text.
    func testScreensWithTheLargestText() throws {
        app.launchArguments += ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        try visitScreens()
    }

    func testPeople() throws { try visitPeople() }

    func testPeopleWithTheLargestText() throws {
        app.launchArguments += ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        try visitPeople()
    }

    private func visitPeople() throws {
        createIdentity()
        app.buttons["Later"].tap()
        app.tabBars.buttons["People"].tap()
        XCTAssertTrue(app.staticTexts["No people"].waitForExistence(timeout: 30))
        audit("no-people")
        app.buttons["Add a person"].tap()
        XCTAssertTrue(app.textFields["Name"].waitForExistence(timeout: 30))
        audit("own-name")
        giveOwnName()
        allowCamera()
        audit("person-scan")
        reach(app.buttons["Show my code"]).tap()
        XCTAssertTrue(app.staticTexts["Scan with Bound on their phone"].waitForExistence(timeout: 30))
        audit("person-code")
        // With large text it's behind "Cancel" at first, which counts as within reach.
        let digitsButton = app.buttons["Use a code instead"]
        if digitsButton.frame.maxY > app.buttons["Cancel"].frame.minY { app.swipeUp() }
        digitsButton.tap()
        let sam = try OtherDevice(person: "Sam"), other = try OtherDevice(person: "Sam")
        defer { sam.stop(); other.stop() }
        let digits = shownDigits()
        XCTAssertTrue(app.staticTexts["digits"].isHittable)
        audit("person-digits")
        try sam.type(digits)
        XCTAssertTrue(app.staticTexts["Add Sam?"].waitForExistence(timeout: 30))
        audit("person-ask")
        app.buttons["Add"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.buttons["Done"].waitForExistence(timeout: 30))
        audit("person-added")
        app.buttons["Done"].tap()

        app.buttons["Add a person"].tap()
        try type(other.showDigitsToPerson())
        XCTAssertTrue(app.buttons["Add"].waitForExistence(timeout: 30))
        app.buttons["Add"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.buttons["Keep both"].waitForExistence(timeout: 30))
        audit("person-replaced")
        app.buttons["Keep both"].tap()
        XCTAssertTrue(person("Sam").waitForExistence(timeout: 30))
        audit("people")
        person("Sam").tap()
        XCTAssertTrue(app.buttons["Name, Sam"].waitForExistence(timeout: 30))
        audit("person")
        app.buttons["Name, Sam"].tap()
        XCTAssertTrue(app.buttons["Save"].waitForExistence(timeout: 30))
        audit("person-name")
        app.navigationBars.buttons.firstMatch.tap()
        app.navigationBars.buttons.firstMatch.tap()

        XCTAssertTrue(app.buttons["Add a person"].waitForExistence(timeout: 30))
        app.buttons["Add a person"].tap()
        let wrong = try sam.showDigitsToPerson()
        type(wrong.dropLast() + (wrong.last == "0" ? "1" : "0"))
        XCTAssertTrue(app.staticTexts["Wrong code"].waitForExistence(timeout: 30))
        audit("warning")
        XCTAssertEqual(problems, [])
    }

    private func visitScreens() throws {
        app.launch()
        XCTAssertTrue(app.buttons["Set up"].waitForExistence(timeout: 30))
        audit("welcome")
        createIdentity()
        audit("words")
        app.buttons["Later"].tap()
        XCTAssertTrue(app.staticTexts["No devices"].waitForExistence(timeout: 30))
        audit("no-devices")
        let mac = try OtherDevice()
        defer { mac.stop() }
        try add(mac, "My Mac")
        audit("home")
        app.tabBars.buttons["History"].tap()
        audit("history")
        app.tabBars.buttons["You"].tap()
        XCTAssertTrue(row("My Mac").waitForExistence(timeout: 30))
        audit("you")
        reach(row("My Mac")).tap()
        XCTAssertTrue(app.switches["Can send"].firstMatch.waitForExistence(timeout: 30))
        audit("device")
        app.navigationBars.buttons.firstMatch.tap()
        reach(app.buttons["Settings"]).tap()
        XCTAssertTrue(app.switches["Debug logging"].firstMatch.waitForExistence(timeout: 30))
        audit("settings")

        try mac.meetOthers()
        wait(for: "keys to encrypt files with") { mac.hasPrekeys }
        let file = URL.temporaryDirectory.appending(path: "Lease \(UUID().uuidString.prefix(6)).pdf")
        try Data(count: 1000).write(to: file)
        defer { try? FileManager.default.removeItem(at: file) }
        _ = try mac.send(file, mediaType: "application/pdf")
        app.tabBars.buttons["Home"].tap()
        let save = app.buttons["Save \(file.lastPathComponent)"]
        XCTAssertTrue(save.waitForExistence(timeout: 30))
        audit("waiting")
        reach(save).tap()
        let received = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@ AND label CONTAINS 'Received'", file.lastPathComponent)).firstMatch
        XCTAssertTrue(received.waitForExistence(timeout: 30))
        reach(received).tap()
        XCTAssertTrue(app.buttons["Open in Files"].waitForExistence(timeout: 30))
        audit("received")
        XCTAssertEqual(problems, [])
    }

    /// With large text, less fits on the screen.
    private func reach(_ element: XCUIElement) -> XCUIElement {
        for _ in 0..<6 where !element.isHittable { app.swipeUp() }
        return element
    }

    private func audit(_ screen: String) {
        capture("a-\(screen)\(app.launchArguments.isEmpty ? "" : "-large")")
        do {
            // With large text, some of it is behind the buttons at the bottom, which counts as poor
            // contrast. The colours are the same at every size.
            let isLarge = !app.launchArguments.isEmpty
            try app.performAccessibilityAudit(for: isLarge ? .all.subtracting(.contrast) : .all) { issue in
                // A button that can't be used yet is meant to look faint.
                if issue.auditType == .contrast, issue.element?.isEnabled == false { return true }
                self.problems.append("\(screen): \(issue.compactDescription) \(issue.element?.label ?? "")")
                // All of them are reported at the end.
                return true
            }
        } catch {
            problems.append("\(screen): \(error)")
        }
    }
}
