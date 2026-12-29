import XCTest

/// Captures every screen and state for review. Needs a fresh install; see screenshots.sh.
final class ScreenshotTests: XCTestCase {
    private var env: [String: String] { ProcessInfo.processInfo.environment }

    @MainActor private func start(_ settings: [String: String] = [:], arguments: [String] = []) -> XCUIApplication {
        let app = XCUIApplication()
        app.terminate()
        app.launchEnvironment = settings
        app.launchArguments = arguments
        app.launch()
        return app
    }

    @MainActor private func shot(_ name: String) {
        sleep(1) // let animations settle
        let a = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        a.name = name
        a.lifetime = .keepAlways
        add(a)
    }

    @MainActor func testScreens() throws {
        continueAfterFailure = true
        var ready = ["SELFTEST_SERVER": try XCTUnwrap(env["SELFTEST_SERVER"]), "SELFTEST_TOKEN": try XCTUnwrap(env["SELFTEST_TOKEN"])]

        var app = start()
        shot("01-first-run")
        app.openShareSheet(file: "10")
        shot("02-share-sheet")
        app.pickBound()
        XCTAssert(app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'enter the server'")).firstMatch.waitForExistence(timeout: 20))
        shot("03-extension-not-set-up")

        ready["SELFTEST_DELAY"] = "120"
        app = start(ready)
        app.scroll(to: app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Scheduled.'")).firstMatch)
        shot("04-scheduled")

        var wrong = ready
        wrong["SELFTEST_TOKEN"] = String(repeating: "x", count: 40)
        wrong["SELFTEST_DELAY"] = nil
        app = start(wrong)
        app.scroll(to: app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Stopped'")).firstMatch)
        shot("05-stopped")

        ready["SELFTEST_DELAY"] = nil
        app = start(ready)
        app.scroll(to: app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Stored'")).firstMatch)
        let ask = app.buttons["Ask server"].firstMatch
        if ask.isHittable { ask.tap() }
        shot("06-stored")

        ready["SELFTEST_SETUP_ONLY"] = "1"
        app = start(ready)
        shot("07-set-up")
        app.openShareSheet(file: "10")
        app.pickBound()
        XCTAssert(app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Uploading 1 file'")).firstMatch.waitForExistence(timeout: 20))
        shot("08-extension-uploading")
        app = start(ready, arguments: ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXL"])
        shot("11-large-text")
        app.scroll(to: app.buttons["Ask server"].firstMatch)
        shot("12-large-text-transfers")
    }

    /// screenshots.sh switches the simulator to dark mode before this one.
    @MainActor func testDarkScreens() throws {
        let app = start(["SELFTEST_SETUP_ONLY": "1", "SELFTEST_SERVER": try XCTUnwrap(env["SELFTEST_SERVER"]),
                         "SELFTEST_TOKEN": try XCTUnwrap(env["SELFTEST_TOKEN"])])
        shot("09-app-dark")
        app.openShareSheet(file: "10")
        app.pickBound()
        XCTAssert(app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Uploading 1 file'")).firstMatch.waitForExistence(timeout: 20))
        shot("10-extension-dark")
    }
}
