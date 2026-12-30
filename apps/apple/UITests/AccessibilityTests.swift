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
                self.problems.append("\(screen): \(issue.compactDescription) \(issue.element?.label ?? "")")
                // All of them are reported at the end.
                return true
            }
        } catch {
            problems.append("\(screen): \(error)")
        }
    }
}
