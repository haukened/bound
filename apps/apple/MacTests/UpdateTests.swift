import Sparkle
import XCTest
@testable import Bound

/// Decides about updates as if Sparkle had found them. Nothing here uses a network.
@MainActor
final class UpdateTests: XCTestCase {
    private var activity = UpdateRules.Activity()
    private var answers: [SPUUserUpdateChoice] = []
    private lazy var updates = Updates { self.activity }

    override func setUp() async throws { clear() }
    override func tearDown() async throws { clear() }
    private func clear() { for key in ["refusedUpdate", "updatedAt"] { UserDefaults.standard.removeObject(forKey: key) } }

    func testInstallsByItselfOnlyWhenNothingIsDisturbed() {
        func next(_ activity: UpdateRules.Activity) -> UpdateRules.Next { UpdateRules.next(isAsked: false, isAutomatic: true, activity) }
        XCTAssertEqual(next(.init()), .install)
        XCTAssertEqual(next(.init(hasWindow: true)), .wait)
        XCTAssertEqual(next(.init(isMoving: true)), .wait)
        XCTAssertEqual(next(.init(isSending: true)), .wait)
        XCTAssertEqual(next(.init(isWaitingForOwner: true)), .wait)
        XCTAssertEqual(next(.init(isAddingDevice: true)), .wait)
    }

    func testTheOwnersChoiceWaitsOnlyForWhatWouldBreak() {
        func next(_ activity: UpdateRules.Activity) -> UpdateRules.Next { UpdateRules.next(isAsked: true, isAutomatic: false, activity) }
        XCTAssertEqual(next(.init(hasWindow: true, isWaitingForOwner: true)), .install)
        XCTAssertEqual(next(.init(isMoving: true)), .wait)
        XCTAssertEqual(next(.init(isSending: true)), .wait)
        XCTAssertEqual(next(.init(isAddingDevice: true)), .wait)
        XCTAssertEqual(UpdateRules.next(isAsked: false, isAutomatic: false, .init()), .drop)
    }

    func testOnlyTestVersionsAreOfferedOthers() {
        XCTAssertEqual(UpdateRules.channels(testVersion: "YES"), ["beta"])
        for other in ["NO", "", "$(BOUND_TEST_VERSION)", nil] { XCTAssertEqual(UpdateRules.channels(testVersion: other), []) }
        XCTAssertEqual(Bundle.main.object(forInfoDictionaryKey: "BoundIsTestVersion") as? String, "NO")
    }

    func testATestVersionShowsItsBuildNumber() {
        func shown(_ isTest: String) -> String {
            UpdatesCard.installed(["CFBundleShortVersionString": "0.2.0", "CFBundleVersion": "61", "BoundIsTestVersion": isTest])
        }
        XCTAssertEqual(shown("YES"), "0.2.0 (61)")
        XCTAssertEqual(shown("NO"), "0.2.0")
    }

    func testComesBackWithoutAWindowOnce() {
        let now = Date.now
        XCTAssertTrue(UpdateRules.isBack(from: now - 10, now: now))
        XCTAssertFalse(UpdateRules.isBack(from: now - 1000, now: now))
        XCTAssertFalse(UpdateRules.isBack(from: now + 10, now: now))
        XCTAssertFalse(Updates.isBack())
        UserDefaults.standard.set(Date.now, forKey: "updatedAt")
        XCTAssertTrue(Updates.isBack())
        XCTAssertFalse(Updates.isBack())
    }

    func testWaitsForAFileAndThenInstalls() async throws {
        activity.isMoving = true
        updates.found("0.2.1", build: "2", answer: answer)
        XCTAssertEqual(answers, [.install])
        XCTAssertEqual(updates.state, .getting("0.2.1", nil))
        updates.showReady(toInstallAndRelaunch: answer)
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(answers.count, 1)
        XCTAssertEqual(updates.state, .ready("0.2.1"))
        activity.isMoving = false
        for _ in 0..<80 where answers.count == 1 { try await Task.sleep(for: .milliseconds(100)) }
        XCTAssertEqual(answers, [.install, .install])
    }

    func testTheOwnerNeedNotCloseTheWindow() async throws {
        activity.hasWindow = true
        updates.found("0.2.1", build: "2", answer: answer)
        updates.showReady(toInstallAndRelaunch: answer)
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(answers.count, 1)
        updates.install()
        XCTAssertEqual(answers, [.install, .install])
    }

    func testTurningItOffStopsWhatIsGoingOn() async throws {
        var stopped = 0
        updates.found("0.2.1", build: "2", answer: answer)
        updates.showDownloadInitiated { stopped += 1 }
        updates.setAutomatic(false)
        XCTAssertEqual(stopped, 1)
        updates.dismissUpdateInstallation()
        XCTAssertEqual(updates.state, .idle)

        updates.setAutomatic(true)
        activity.hasWindow = true
        updates.showReady(toInstallAndRelaunch: answer)
        updates.setAutomatic(false)
        XCTAssertEqual(answers, [.install, .skip])
        XCTAssertEqual(updates.state, .idle)
    }

    func testOnlyOffersWhileItIsOff() {
        updates.setAutomatic(false)
        updates.found("0.2.1", build: "2", answer: answer)
        updates.dismissUpdateInstallation()
        XCTAssertEqual(answers, [.dismiss])
        XCTAssertEqual(updates.state, .available("0.2.1"))
    }

    func testARefusedVersionIsOnlyOfferedAfterwards() {
        updates.found("0.2.1", build: "2", answer: answer)
        updates.dismissUpdateInstallation()
        updates.refused()
        XCTAssertEqual(updates.state, .available("0.2.1"))
        updates.found("0.2.1", build: "2", answer: answer)
        updates.found("0.2.2", build: "3", answer: answer)
        XCTAssertEqual(answers, [.install, .dismiss, .install])
    }

    func testSaysWhatFailed() {
        func error(_ code: SUError, _ cause: NSError? = nil) -> NSError {
            NSError(domain: SUSparkleErrorDomain, code: Int(code.rawValue), userInfo: cause.map { [NSUnderlyingErrorKey: $0] } ?? [:])
        }
        updates.failed(error(.downloadError, NSError(domain: NSURLErrorDomain, code: NSURLErrorNotConnectedToInternet)))
        XCTAssertEqual(updates.state, .failed("Not checked, offline"))
        updates.failed(error(.appcastParseError))
        XCTAssertEqual(updates.state, .failed("Not checked, try again later"))
        updates.failed(error(.runningTranslocated))
        XCTAssertEqual(updates.state, .failed("Not checked, move Bound to Applications"))
        updates.found("0.2.1", build: "2", answer: answer)
        updates.failed(error(.installationError, error(.validationError)))
        updates.dismissUpdateInstallation()
        XCTAssertEqual(updates.state, .failed("Not updated, file damaged"))
    }

    func testDebugBuildsNeverCheck() {
        XCTAssertFalse(updates.canCheck)
        updates.check()
        XCTAssertEqual(updates.state, .idle)
    }

    private func answer(_ choice: SPUUserUpdateChoice) { answers.append(choice) }
}
