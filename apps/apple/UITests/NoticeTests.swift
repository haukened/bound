import XCTest

/// Files that wait at the relay while Bound is closed. A simulator shows a push as it comes, without
/// starting the process that asks the relay, so Bound does that process's work for a moment. Nothing has
/// to be nearby: the iPhone gets its identity with the recovery key.
@MainActor
final class NoticeTests: AppTestCase {
    private let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
    private let folder = URL.temporaryDirectory.appending(path: UUID().uuidString)
    private let tag = String(UUID().uuidString.prefix(6))
    private var mac: OtherDevice!
    private var sam: OtherDevice?
    /// Whose files these are.
    private var sender: OtherDevice { sam ?? mac }

    override func setUp() async throws {
        try await super.setUp()
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        mac?.stop()
        sam?.stop()
        try FileManager.default.removeItem(at: folder)
    }

    func testNotices() throws {
        guard let code = ProcessInfo.processInfo.environment["NOTICE_RELAY_CODE"] else { throw XCTSkip("Run it with with-relay.sh.") }
        try joinThroughRelay(code)

        // If nobody could ask the relay, tapping it still leads to the file.
        let first = try send("First \(tag).pdf")
        try push(first)
        let plain = notice("A file is waiting")
        XCTAssertTrue(plain.waitForExistence(timeout: 30))
        capture("90-plain")
        plain.tap()
        XCTAssertTrue(app.staticTexts["First \(tag).pdf, From My Mac"].waitForExistence(timeout: 60))
        XCTAssertTrue(app.buttons["Save"].exists)
        capture("91-opened")
        app.terminate()

        // With the sender and the file, and Bound closed.
        ask(about: first)
        try choose("Save", about: "First \(tag).pdf")
        wait(for: "delivery", atMost: 90) { self.status(of: first) == .delivered }
        openNotices()
        XCTAssertTrue(notice("Received from My Mac", "First \(tag).pdf").waitForExistence(timeout: 30))
        XCTAssertFalse(notice("From My Mac", "First \(tag).pdf, PDF").exists)
        capture("93-received")
        closeNotices()
        app.terminate()

        let second = try send("Second \(tag).pdf")
        ask(about: second)
        try choose("Decline", about: "Second \(tag).pdf")
        wait(for: "the answer", atMost: 90) { self.status(of: second) == .declined }
        app.terminate()

        // It ends before the owner answers.
        let third = try send("Third \(tag).pdf")
        ask(about: third)
        try choose("Save", about: "Third \(tag).pdf") {
            try mac.cancel(third)
            wait(for: "the relay to forget it") { self.mac.files.first { $0.id == third.id }?.relayCopy == .over }
        }
        openNotices()
        XCTAssertTrue(notice("No longer available", "Third \(tag).pdf").waitForExistence(timeout: 60))
        capture("94-gone")
        closeNotices()
        app.terminate()

        // The relay says nothing about a file that isn't there, and what else the push says isn't shown.
        ask(about: Data(repeating: 9, count: 16))
        openNotices()
        XCTAssertTrue(notice("A file is waiting").waitForExistence(timeout: 30))
        XCTAssertFalse(notice("Foreign").exists)
        pull(notice("A file is waiting"))
        XCTAssertFalse(springboard.buttons["Save"].firstMatch.waitForExistence(timeout: 5))
        closeNotices()

        // Without asking. The process that shows the notification is gone when it arrives.
        saveAutomatically()
        let fourth = try send("Fourth \(tag).pdf", size: 70_000_000)
        ask(about: fourth)
        openNotices()
        XCTAssertTrue(notice("From My Mac", "Fourth \(tag).pdf").waitForExistence(timeout: 30))
        capture("95-coming")
        closeNotices()
        wait(for: "delivery without a question", atMost: 120) { self.status(of: fourth) == .delivered }
        openNotices()
        XCTAssertTrue(notice("Received from My Mac", "Fourth \(tag).pdf").waitForExistence(timeout: 30))
        capture("96-saved")
        closeNotices()
    }

    /// A push can say anything if the process that checks it doesn't run. It gets no buttons then, and
    /// tapping it only opens the file that it's about.
    func testAPushWithItsOwnWords() throws {
        try joinThroughRelay(relayCode(2))
        app.launch()
        XCTAssertTrue(app.tabBars.buttons["You"].waitForExistence(timeout: 30))
        app.terminate()
        let file = try send("Real \(tag).pdf")
        for category in ["waiting", "waiting.", "sent"] {
            let title = "From Sam \(category)"
            try push(file, saying: ["title": title, "body": "Holiday \(tag).jpg"], category: category)
            let shown = notice(title)
            XCTAssertTrue(shown.waitForExistence(timeout: 30))
            pull(shown)
            XCTAssertFalse(springboard.buttons["Save"].firstMatch.waitForExistence(timeout: 5))
            XCTAssertFalse(springboard.buttons["Decline"].firstMatch.exists)
            capture("89-own-words")
            closeNotices()
            closeNotices()
        }
        try push(file, saying: ["title": "From Sam", "body": "Holiday \(tag).jpg"], category: "waiting")
        let shown = notice("From Sam", "Holiday \(tag).jpg")
        XCTAssertTrue(shown.waitForExistence(timeout: 30))
        shown.tap()
        XCTAssertTrue(app.staticTexts["Real \(tag).pdf, From My Mac"].waitForExistence(timeout: 60))
        XCTAssertTrue(app.buttons["Save"].exists)
        XCTAssertEqual(status(of: file), .waiting)
    }

    /// Somebody else's files always wait for an answer, and the owner's Mac can be first to give one.
    func testNoticesAboutPeople() throws {
        try joinThroughRelay(relayCode(1))
        let sam = try OtherDevice(person: "Sam")
        self.sam = sam
        app.launch()
        openPeople()
        try add(person: sam, "Sam")
        app.buttons["Done"].tap()
        app.terminate()
        try sam.useRelays()
        wait(for: "the Mac to have Sam", atMost: 60) { self.mac.people?.people.count == 1 }

        let first = try send("First \(tag).pdf")
        ask(about: first)
        try choose("Save", about: "First \(tag).pdf")
        wait(for: "delivery", atMost: 90) { self.status(of: first) == .delivered }
        openNotices()
        XCTAssertTrue(notice("Received from Sam", "First \(tag).pdf").waitForExistence(timeout: 30))
        closeNotices()
        app.terminate()

        // The Mac saves it while the owner looks at the question.
        saveAutomatically()
        let second = try send("Second \(tag).pdf")
        ask(about: second)
        try choose("Save", about: "Second \(tag).pdf") { try saveOnMac(second) }
        openNotices()
        XCTAssertTrue(notice("Saved on My Mac", "Second \(tag).pdf").waitForExistence(timeout: 60))
        capture("98-elsewhere")
        closeNotices()
        XCTAssertNotNil(mac.content(of: "Second \(tag).pdf"))
        app.terminate()

        // The Mac saves it, and then the owner opens the notification, which is still there.
        let third = try send("Third \(tag).pdf")
        ask(about: third)
        try saveOnMac(third)
        openNotices()
        let old = notice("From Sam", "Third \(tag).pdf")
        XCTAssertTrue(old.waitForExistence(timeout: 30))
        old.tap()
        XCTAssertTrue(app.staticTexts["Third \(tag).pdf, From Sam"].waitForExistence(timeout: 60))
        XCTAssertTrue(app.staticTexts["Saved on My Mac"].waitForExistence(timeout: 60))
        capture("99-opened-elsewhere")
    }

    private func saveOnMac(_ file: TransferInfo) throws {
        // Of the devices in this process, only the one that connected last hears from iOS what arrived.
        mac.leaveRelays()
        try mac.useRelays()
        wait(for: "the Mac to ask") { self.mac.files.contains { $0.id == file.id && $0.status == .waiting } }
        try mac.accept(mac.files.first { $0.id == file.id }!)
        wait(for: "the Mac to have it", atMost: 60) { self.status(of: file) == .delivered }
    }

    /// Does what iOS starts a process for, and closes it again.
    private func ask(about file: TransferInfo) { ask(about: file.id) }
    private func ask(about transfer: Data) {
        app.launchEnvironment["BOUND_TEST_NOTICE"] = inPush(transfer)
        app.launch()
        XCTAssertTrue(app.staticTexts["Shown"].waitForExistence(timeout: 60))
        app.terminate()
        app.launchEnvironment["BOUND_TEST_NOTICE"] = nil
    }

    private func openNotices() {
        let top = springboard.coordinate(withNormalizedOffset: CGVector(dx: 0.2, dy: 0))
        top.press(forDuration: 0.1, thenDragTo: springboard.coordinate(withNormalizedOffset: CGVector(dx: 0.2, dy: 0.8)))
    }
    private func closeNotices() { XCUIDevice.shared.press(.home) }

    /// Pulls the banner open and presses a button. `first` happens in between.
    private func choose(_ choice: String, about name: String, first: () throws -> Void = {}) throws {
        let shown = notice(sam == nil ? "From My Mac" : "From Sam", name)
        XCTAssertTrue(shown.waitForExistence(timeout: 30))
        capture("92-notice")
        pull(shown)
        let button = springboard.buttons[choice].firstMatch
        XCTAssertTrue(button.waitForExistence(timeout: 30))
        capture("92-\(choice)")
        try first()
        button.tap()
    }

    private func pull(_ shown: XCUIElement) {
        let middle = shown.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
        middle.press(forDuration: 0.1, thenDragTo: middle.withOffset(CGVector(dx: 0, dy: 250)))
    }

    private func saveAutomatically() {
        app.launch()
        app.tabBars.buttons["You"].tap()
        // It has no push, and this iPhone would like some.
        app.buttons["Relay, Online"].tap()
        XCTAssertTrue(app.staticTexts["Can't notify this iPhone, Open Bound to get your files."].waitForExistence(timeout: 30))
        capture("97-no-push")
        app.navigationBars.buttons.firstMatch.tap()
        app.buttons["Settings"].tap()
        app.switches["Save automatically"].firstMatch.switches.firstMatch.tap()
        app.terminate()
    }

    private func inPush(_ transfer: Data) -> String {
        transfer.base64EncodedString().replacing("+", with: "-").replacing("/", with: "_").replacing("=", with: "")
    }

    /// What the relay sends to Apple.
    private func push(_ file: TransferInfo, saying alert: Any = "A file is waiting", category: String? = nil) throws {
        var aps: [String: Any] = ["alert": alert, "mutable-content": 1]
        aps["category"] = category
        let payload: [String: Any] = ["aps": aps, "t": inPush(file.id)]
        let environment = ProcessInfo.processInfo.environment
        let place = URL(filePath: environment["PUSHES"]!).appending(path: "\(environment["SIMULATOR_UDID"]!)_\(UUID().uuidString).apns")
        try JSONSerialization.data(withJSONObject: payload).write(to: place, options: .atomic)
    }

    private func notice(_ title: String, _ body: String = "") -> XCUIElement {
        springboard.buttons.matching(NSPredicate(format: "label CONTAINS %@ AND label CONTAINS %@", title, body.isEmpty ? title : body)).firstMatch
    }

    private func status(of file: TransferInfo) -> TransferStatus? { sender.files.first { $0.id == file.id }?.status }

    private func send(_ name: String, size: Int = 3_000_000) throws -> TransferInfo {
        let file = folder.appending(path: name)
        try Data((0..<size).map { UInt8(truncatingIfNeeded: $0 &* 31) }).write(to: file)
        var sent: TransferInfo?
        // The keys to encrypt it with come through the relay.
        wait(for: "keys to encrypt files with", atMost: 60) {
            sent = sent ?? (try? self.sam.map { try $0.send(file, to: $0.people!.people[0].id, mediaType: "application/pdf") } ?? self.mac.send(file, mediaType: "application/pdf"))
            return sent != nil
        }
        wait(for: "the relay to have it") { self.sender.files.first { $0.id == sent!.id }?.relayCopy == .everything }
        return sent!
    }

    private func joinThroughRelay(_ code: String) throws {
        app.launchEnvironment["BOUND_TEST_RELAY"] = ProcessInfo.processInfo.environment["BOUND_TEST_RELAY"]
        app.launchEnvironment["BOUND_TEST_PUSH"] = "token"
        mac = try OtherDevice(setUpAs: "My Mac")
        add(relay: code, to: mac)
        try mac.useOnlyRelay()
        wait(for: "the Mac to reach the relay") { self.mac.isOnline }

        app.launch()
        XCTAssertTrue(app.buttons["Use recovery key"].waitForExistence(timeout: 30))
        app.buttons["Use recovery key"].tap()
        let key = app.textFields["Recovery key"]
        XCTAssertTrue(key.waitForExistence(timeout: 30))
        key.tap()
        enter(mac.words.components(separatedBy: " "), into: "Recovery key")
        app.buttons["Continue"].tap()
        let address = app.textFields["Address"]
        XCTAssertTrue(address.waitForExistence(timeout: 30))
        address.tap()
        address.typeText("relay.example")
        app.buttons["Continue"].tap()
        XCTAssertTrue(app.staticTexts["Name this iPhone"].waitForExistence(timeout: 30))
        app.buttons["Continue"].tap()
        XCTAssertTrue(app.staticTexts["Remove lost devices"].waitForExistence(timeout: 30))
        // It isn't lost.
        app.switches["My Mac"].tap()
        app.buttons["Continue"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.staticTexts["Recovered"].waitForExistence(timeout: 30))
        app.buttons["Done"].tap()
        wait(for: "the Mac to hear of the iPhone", atMost: 60) { self.mac.deviceCount == 2 }

        app.tabBars.buttons["You"].tap()
        app.buttons["Settings"].tap()
        let switches = app.switches["Notifications"].firstMatch
        XCTAssertTrue(switches.waitForExistence(timeout: 30))
        if switches.value as? String == "0" {
            switches.switches.firstMatch.tap()
            let allow = springboard.buttons["Allow"].firstMatch
            if allow.waitForExistence(timeout: 10) { allow.tap() }
        }
        app.terminate()
    }
}
