import XCTest

/// Shares a file through the real share sheet. sim-check.sh supplies the server and checks the result.
final class ShareTests: XCTestCase {
    @MainActor
    func testShareFromTheShareSheet() throws {
        let env = ProcessInfo.processInfo.environment
        let app = XCUIApplication()
        app.launchEnvironment = ["SELFTEST_SETUP_ONLY": "1",
                                 "SELFTEST_SERVER": try XCTUnwrap(env["SELFTEST_SERVER"]),
                                 "SELFTEST_TOKEN": try XCTUnwrap(env["SELFTEST_TOKEN"])]
        app.launch()

        app.openShareSheet(file: "100")
        app.pickBound()

        let uploading = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Uploading 1 file'")).firstMatch
        if !uploading.waitForExistence(timeout: 30) {
            print(app.debugDescription)
            return XCTFail("The extension didn't queue the file")
        }
        app.buttons.matching(NSPredicate(format: "label == 'Close'")).allElementsBoundByIndex.last?.tap()
        XCTAssert(uploading.waitForNonExistence(timeout: 10))
    }

    /// The row has to change by itself: P3 depends on it telling the truth.
    @MainActor
    func testStoppedThenResumedThenDeleted() throws {
        let env = ProcessInfo.processInfo.environment
        var settings = ["SELFTEST_SERVER": try XCTUnwrap(env["SELFTEST_SERVER"]), "SELFTEST_TOKEN": String(repeating: "x", count: 40)]
        let app = XCUIApplication()
        app.launchEnvironment = settings
        app.launch()
        let stopped = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Stopped: the server refused'")).firstMatch
        app.scroll(to: stopped)
        XCTAssert(stopped.waitForExistence(timeout: 10), "A refused upload doesn't show as stopped")

        app.terminate()
        settings["SELFTEST_TOKEN"] = env["SELFTEST_TOKEN"]
        settings["SELFTEST_SETUP_ONLY"] = "1"
        app.launchEnvironment = settings
        app.launch()
        let resume = app.buttons["Resume"].firstMatch
        app.scroll(to: resume).tap()
        XCTAssert(resume.waitForNonExistence(timeout: 20))
        // The caption holds the time and ID, so it identifies this upload. The newest is first.
        let caption = app.staticTexts.matching(NSPredicate(format: "label CONTAINS ' · '")).firstMatch.label
        app.buttons["Delete"].firstMatch.tap()
        XCTAssert(app.staticTexts[caption].waitForNonExistence(timeout: 15), "The transfer wasn't deleted")
    }
}

extension XCUIApplication {
    /// Makes a test file in the app and opens the share sheet for it.
    @MainActor func openShareSheet(file megabytes: String) {
        scroll(to: buttons["Make a \(megabytes) MB file"]).tap()
        let share = buttons["Share test-\(megabytes)MB.bin"]
        XCTAssert(share.waitForExistence(timeout: 20))
        scroll(to: share).tap()
        XCTAssert(boundInShareSheet.waitForExistence(timeout: 20), "Bound isn't in the share sheet")
    }

    /// iOS lists the extension under the app's name.
    @MainActor var boundInShareSheet: XCUIElement {
        cells.matching(identifier: "shareCell").matching(NSPredicate(format: "label == 'Bound Upload Test'")).firstMatch
    }
    @MainActor func pickBound() { boundInShareSheet.tap() }

    @MainActor @discardableResult func scroll(to element: XCUIElement) -> XCUIElement {
        for _ in 0..<8 where !(element.exists && element.isHittable) { swipeUp(velocity: .slow) }
        return element
    }
}
