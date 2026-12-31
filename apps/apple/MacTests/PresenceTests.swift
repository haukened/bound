import LocalAuthentication
import XCTest
@testable import Bound

@MainActor
final class PresenceTests: XCTestCase {
    /// How often the owner is asked if the system answers with these errors first, and what comes of it.
    private func ask(_ errors: [any Error]) async -> (asked: Int, failure: (any Error)?) {
        var asked = 0
        do {
            try await askOwner {
                asked += 1
                if asked <= errors.count { throw errors[asked - 1] }
            }
            return (asked, nil)
        } catch { return (asked, error) }
    }

    func testAsksAgainIfTheSystemsScreenNeverCame() async {
        // Apple doesn't document this number. The system says "UI activation timed out after 5 seconds".
        let tooSlow = NSError(domain: LAErrorDomain, code: -1000)
        for errors in [[], [tooSlow], [tooSlow, tooSlow]] {
            let result = await ask(errors)
            XCTAssertEqual(result.asked, errors.count + 1)
            XCTAssertNil(result.failure)
        }
        let result = await ask([tooSlow, tooSlow, tooSlow])
        XCTAssertEqual(result.asked, 3)
        XCTAssertEqual(result.failure as? NSError, tooSlow, "The owner is told")
    }

    func testAnAnswerIsAnAnswer() async {
        for code in [LAError.userCancel, .appCancel, .systemCancel, .userFallback] {
            let result = await ask([LAError(code)])
            XCTAssertEqual(result.asked, 1)
            guard case PresenceError.notConfirmed? = result.failure else { return XCTFail("\(code)") }
        }
        let result = await ask([LAError(.passcodeNotSet)])
        guard result.asked == 1, case PresenceError.noPasscode? = result.failure else { return XCTFail() }
    }
}
