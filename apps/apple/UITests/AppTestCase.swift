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

    private var isDescribing = false

    /// Says what was on screen, since a build server keeps no pictures.
    override func record(_ issue: XCTIssue) {
        // Reading the screen can fail too, and would end up here again.
        guard !isDescribing else { return super.record(issue) }
        isDescribing = true
        defer { isDescribing = false }
        var issue = issue
        let texts = app.state == .runningForeground ? Array(shownTexts().prefix(12)) : ["(not in front)"]
        let alerts = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.allElementsBoundByIndex.map { $0.label }
        issue.compactDescription += " | On screen: \(texts.joined(separator: " / ")) | Alerts: \(alerts.joined(separator: " / "))"
        super.record(issue)
    }

    /// From one picture of the screen. To look for each text again fails once one of them is gone.
    private func shownTexts() -> [String] { Self.texts(in: try? app.snapshot()) }

    private static func texts(in part: (any XCUIElementSnapshot)?) -> [String] {
        guard let part else { return [] }
        return (part.elementType == .staticText ? [part.label] : []) + part.children.flatMap { texts(in: $0) }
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

    /// Any word can be in a recovery key, "wrong" too.
    func other(than word: String) -> String { word == "wrong" ? "right" : "wrong" }

    /// The simulator shows the system's passcode screen, and accepts any passcode.
    func confirmIfAsked() {
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let passcode = springboard.secureTextFields.firstMatch
        // Build servers can take long to show it, and can lose what's typed.
        guard passcode.waitForExistence(timeout: 60) else { return }
        capture("passcode")
        for _ in 0..<3 {
            passcode.typeText("1\n")
            if passcode.waitForNonExistence(timeout: 10) { return }
        }
        XCTFail("The passcode wasn't accepted.")
    }

    /// Types recovery words, in place of any before. A slow computer can lose some of so many letters.
    func enter(_ words: [String], into label: String) {
        // Its label also says if the words before were wrong.
        let field = app.textFields.matching(NSPredicate(format: "label BEGINSWITH %@", label)).firstMatch
        let text = words.joined(separator: " ")
        for _ in 0..<3 {
            let before = field.value as? String ?? ""
            field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: max(before.count, 1)) + text)
            if field.value as? String == text { return }
        }
        XCTFail("The words didn't arrive as typed.")
    }

    /// Gets an identity back from the welcome screen, through its relay. All its devices are removed but this one.
    func recover(with words: String, keeping kept: String? = nil) {
        XCTAssertTrue(app.buttons["Use recovery key"].waitForExistence(timeout: 30))
        app.buttons["Use recovery key"].tap()
        let key = app.textFields["Recovery key"]
        XCTAssertTrue(key.waitForExistence(timeout: 30))
        key.tap()
        enter(words.components(separatedBy: " "), into: "Recovery key")
        app.buttons["Continue"].tap()
        let address = app.textFields["Address"]
        XCTAssertTrue(address.waitForExistence(timeout: 30))
        // The largest text leaves it behind the button.
        if !app.launchArguments.isEmpty { app.swipeUp() }
        address.tap()
        address.typeText("relay.example")
        app.buttons["Continue"].tap()
        XCTAssertTrue(app.staticTexts["Name this iPhone"].waitForExistence(timeout: 30))
        app.buttons["Continue"].tap()
        XCTAssertTrue(app.staticTexts["Remove lost devices"].waitForExistence(timeout: 30))
        if let kept { app.switches[kept].tap() }
        app.buttons["Continue"].tap()
        confirmIfAsked()
    }

    /// Saves a screenshot for a person to look at, if `TEST_RUNNER_SCREENSHOTS` names a folder.
    func capture(_ name: String) {
        guard let folder = ProcessInfo.processInfo.environment["SCREENSHOTS"] else { return }
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(filePath: folder).appending(path: "\(name).png"))
    }

    /// A device that can be opened. It says how its keys are kept, or that it has yet to hear of a removal.
    func row(_ name: String) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@ OR label BEGINSWITH %@", "\(name), Software keys", "\(name), Not updated")).firstMatch
    }

    func openScanner() {
        app.buttons["Add a device"].tap()
        allowCamera()
    }

    func allowOnlyCamera() {
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Allow"].firstMatch
        XCTAssertTrue(allow.waitForExistence(timeout: 30))
        allow.tap()
    }

    func allowCamera() {
        allowOnlyCamera()
        XCTAssertTrue(app.buttons["Enter code"].waitForExistence(timeout: 30))
    }

    func type(_ digits: some StringProtocol) {
        app.buttons["Enter code"].tap()
        let field = app.textFields["Code, 8 digits"]
        XCTAssertTrue(field.waitForExistence(timeout: 30))
        field.typeText(String(digits.prefix(5)))
        capture("21-type")
        field.typeText(String(digits.dropFirst(5)))
    }

    /// A person's row, if there's nothing to say about them.
    func person(_ name: String) -> XCUIElement { app.buttons[name].firstMatch }

    /// The first time, before anybody can be added.
    func giveOwnName() {
        let field = app.textFields["Name"]
        XCTAssertTrue(field.waitForExistence(timeout: 30))
        field.tap()
        field.typeText("Ana")
        app.buttons["Continue"].tap()
    }

    /// Opens "Add a person" for the first time, with the camera.
    func openPeople() {
        app.tabBars.buttons["People"].tap()
        XCTAssertTrue(app.buttons["Add a person"].waitForExistence(timeout: 30))
        app.buttons["Add a person"].tap()
        giveOwnName()
        // After adding a device, the camera is allowed already.
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Allow"].firstMatch
        if allow.waitForExistence(timeout: 5) { allow.tap() }
        XCTAssertTrue(app.buttons["Enter code"].waitForExistence(timeout: 30))
    }

    /// The digits on the screen.
    func shownDigits() -> String {
        let digits = app.staticTexts["digits"]
        wait(for: "the digits") { digits.exists && digits.label.count == 15 }
        return digits.label.replacingOccurrences(of: " ", with: "")
    }

    /// One of the codes that `with-relay.sh` made, for the owner's relay or that of the person. Each lets one
    /// owner in, and both simulators have the same ones, so every test says which are its own.
    func relayCode(_ number: Int, isTheirs: Bool = false) throws -> String {
        let environment = ProcessInfo.processInfo.environment
        guard let codes = environment[isTheirs ? "THEIR_RELAY_CODES" : "PEOPLE_RELAY_CODES"] else { throw XCTSkip("Run it with with-relay.sh.") }
        for name in ["BOUND_TEST_RELAY", "BOUND_TEST_THEIR_RELAY"] { app.launchEnvironment[name] = environment[name] }
        return String(codes.split(separator: "|")[number])
    }

    /// Has another device's owner use a relay. Not an async test, or the main queue would stand still, and
    /// with it the device.
    func add(relay code: String, to device: OtherDevice) {
        let added = expectation(description: "the relay")
        Task {
            try await device.useRelay(code)
            added.fulfill()
        }
        wait(for: [added], timeout: 30)
    }

    /// Adds a person who shows a code, from the screen with the camera. Ends on the one that says so.
    func add(person: OtherDevice, _ name: String) throws {
        try type(person.showDigitsToPerson())
        XCTAssertTrue(app.staticTexts["Add \(name)?"].waitForExistence(timeout: 30))
        app.buttons["Add"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.buttons["Send a file"].waitForExistence(timeout: 30))
        wait(for: "\(name) to finish") { person.finished }
    }

    /// Has the two devices of a person who's shown as `name` change their list apart from each other, and this
    /// iPhone hear both. Both devices have met it before.
    func changeTwice(_ one: OtherDevice, _ other: OtherDevice, _ name: String) throws {
        for device in [one, other] { device.goAway() }
        XCTAssertTrue(person(name).waitForExistence(timeout: 60))
        for device in [one, other] { try device.changeApart() }
        try one.meetOthers()
        XCTAssertTrue(app.buttons["\(name), Nearby"].waitForExistence(timeout: 60))
        wait(for: "the first to see the iPhone") { !one.peopleNearby.isEmpty }
        one.goAway()
        XCTAssertTrue(person(name).waitForExistence(timeout: 60))
        try other.meetOthers()
        XCTAssertTrue(app.buttons["\(name), Sending paused"].waitForExistence(timeout: 60))
    }

    func wait(for what: String, atMost seconds: TimeInterval = 30, _ isDone: @escaping () -> Bool) {
        let done = expectation(for: NSPredicate { _, _ in isDone() }, evaluatedWith: nil)
        done.expectationDescription = what
        wait(for: [done], timeout: seconds)
    }

    /// Writes the recovery key down, from the screen that shows it. Bound then goes back to the tab it was on.
    @discardableResult
    func saveWords(backTo title: String = "No devices") -> [String] {
        let words = shownWords()
        app.buttons["Continue"].tap()
        XCTAssertTrue(app.textFields.element(boundBy: 2).waitForExistence(timeout: 30))
        for index in 0..<3 {
            let field = app.textFields.element(boundBy: index)
            let number = Int(field.label.dropFirst("Word ".count))!
            field.tap()
            field.typeText(words[number - 1])
        }
        app.buttons["Continue"].tap()
        XCTAssertTrue(app.staticTexts[title].waitForExistence(timeout: 30))
        return words
    }

    /// Adds another device, which shows its code.
    /// With `endsSetup`, Bound then offers a relay.
    func add(_ device: OtherDevice, _ name: String, endsSetup: Bool = false, replaces old: String? = nil) throws {
        app.buttons["Add a device"].tap()
        if name == "My Mac" { allowCamera() }
        XCTAssertTrue(app.buttons["Enter code"].waitForExistence(timeout: 30))
        try type(device.showDigits(name: name))
        XCTAssertTrue(app.buttons["Add"].waitForExistence(timeout: 30))
        app.buttons["Add"].tap()
        confirmIfAsked()
        if name != "My Mac" {
            // With others already there, it may have taken the place of one of them.
            XCTAssertTrue(app.staticTexts["\(name) added"].waitForExistence(timeout: 30))
            if let old {
                capture("34-replaced")
                app.buttons["\(old), Remove"].tap()
                XCTAssertTrue(app.alerts["Remove \(old)?"].waitForExistence(timeout: 30))
                app.alerts.buttons["Remove"].tap()
                confirmIfAsked()
            } else {
                app.buttons["Keep all"].tap()
            }
        }
        XCTAssertTrue(endsSetup ? app.staticTexts["Add a relay"].waitForExistence(timeout: 30) : row(name).waitForExistence(timeout: 30))
        wait(for: "\(name) to finish") { device.finished }
    }

    /// The same with a tablet as well. All three have met.
    func pairWithMacAndTablet() throws -> (mac: OtherDevice, tablet: OtherDevice) {
        let mac = try pairWithMac(), tablet = try OtherDevice()
        app.tabBars.buttons["You"].tap()
        try add(tablet, "Tablet")
        app.tabBars.buttons["Home"].tap()
        try tablet.meetOthers()
        wait(for: "keys to encrypt files with") { tablet.hasPrekeys && tablet.isNearAnother }
        XCTAssertTrue(app.buttons["Tablet, Software keys, Nearby"].waitForExistence(timeout: 30))
        return (mac, tablet)
    }

    /// Sets the app up, adds a Mac, and has both find each other.
    func pairWithMac() throws -> OtherDevice {
        createIdentity()
        app.buttons["Later"].tap()
        let mac = try OtherDevice()
        openScanner()
        try type(mac.showDigits())
        XCTAssertTrue(app.buttons["Add"].waitForExistence(timeout: 30))
        app.buttons["Add"].tap()
        confirmIfAsked()
        wait(for: "the other device to finish") { mac.finished }
        try mac.meetOthers()
        wait(for: "keys to encrypt files with") { mac.hasPrekeys && mac.isNearAnother }
        XCTAssertTrue(app.buttons["My Mac, Software keys, Nearby"].waitForExistence(timeout: 30))
        return mac
    }
}

extension AppTestCase {
    /// A folder in Files with a tool, a link to it, and a link that leads outside.
    func makeFolder() throws -> URL {
        let files = FileManager.default, place = try onMyiPhone()
        // A test that was stopped leaves its own, and with several the new one is below the screen.
        for old in try files.contentsOfDirectory(atPath: place.path) where old.hasPrefix("Trip ") {
            try files.removeItem(at: place.appending(path: old))
        }
        let folder = place.appending(path: "Trip \(UUID().uuidString.prefix(6))")
        let tool = folder.appending(path: "Parts/tool").path
        try files.createDirectory(at: folder.appending(path: "Parts"), withIntermediateDirectories: true)
        try Data("#!/bin/sh".utf8).write(to: URL(filePath: tool))
        try files.setAttributes([.posixPermissions: 0o755], ofItemAtPath: tool)
        try files.createSymbolicLink(atPath: folder.appending(path: "latest").path, withDestinationPath: "Parts/tool")
        try files.createSymbolicLink(atPath: folder.appending(path: "outside").path, withDestinationPath: "/etc")
        return folder
    }

    /// Picks a folder to send, up to "Send to".
    func pick(folder name: String) {
        app.buttons["Send"].tap()
        XCTAssertTrue(app.buttons["Folder"].waitForExistence(timeout: 30))
        capture("90-send-menu")
        app.buttons["Folder"].tap()
        let folder = browse(to: name, in: app), inside = app.cells.matching(NSPredicate(format: "label CONTAINS 'Parts'")).firstMatch
        // Before it's open, "Open" would take the folder around it.
        for _ in 0..<3 where !inside.exists {
            folder.tap()
            _ = inside.waitForExistence(timeout: 20)
        }
        XCTAssertTrue(inside.exists)
        Thread.sleep(forTimeInterval: 2)
        capture("91-picker")
        // While the bar above still moves, a tap does nothing.
        for _ in 0..<3 where !app.staticTexts["Send to"].waitForExistence(timeout: 5) { app.buttons["Open"].firstMatch.tap() }
        XCTAssertTrue(app.staticTexts["Send to"].waitForExistence(timeout: 30))
    }

    /// Where the Files app keeps what isn't in any app's folder.
    func onMyiPhone() throws -> URL {
        let groups = URL(filePath: ProcessInfo.processInfo.environment["SIMULATOR_SHARED_RESOURCES_DIRECTORY"]!).appending(path: "Containers/Shared/AppGroup")
        let all = try FileManager.default.contentsOfDirectory(at: groups, includingPropertiesForKeys: nil)
        // iCloud Drive and Photos have a folder like this too.
        let local = all.first {
            let about = NSDictionary(contentsOf: $0.appending(path: ".com.apple.mobile_container_manager.metadata.plist"))
            return about?["MCMMetadataIdentifier"] as? String == "group.com.apple.FileProvider.LocalStorage"
        }
        return try XCTUnwrap(local).appending(path: "File Provider Storage")
    }

    /// Finds a folder in the Files app or its picker.
    func browse(to name: String, in files: XCUIApplication) -> XCUIElement {
        let there = { (name: String) in files.cells.matching(NSPredicate(format: "label CONTAINS %@", name)).firstMatch }
        for _ in 0..<4 where !there(name).waitForExistence(timeout: 5) {
            if there("On My iPhone").exists { there("On My iPhone").tap() } else { files.buttons["Browse"].firstMatch.tap() }
        }
        XCTAssertTrue(there(name).waitForExistence(timeout: 30))
        // While it still moves in, a tap does nothing.
        Thread.sleep(forTimeInterval: 2)
        return there(name)
    }

    /// Photos starts at the newest ones, so with many the first is above the screen.
    func tapPhotos(_ count: Int, in photos: XCUIApplication) {
        let all = photos.images.matching(identifier: "PXGGridLayout-Info")
        var shown: [XCUIElement] = []
        wait(for: "photos to choose from") {
            shown = all.allElementsBoundByIndex.filter(\.isHittable)
            return shown.count >= count
        }
        for photo in shown.prefix(count) { photo.tap() }
    }

    /// Home, below the sheet, has a button with the same name.
    func send() {
        app.buttons.matching(identifier: "Send").allElementsBoundByIndex.last { $0.isHittable }!.tap()
    }

    /// Opens "Send to" with the newest photo.
    func pickPhoto(with button: String = "Send", arrives: Bool = true) {
        app.buttons[button].tap()
        XCTAssertTrue(app.buttons["Photo"].waitForExistence(timeout: 30))
        app.buttons["Photo"].tap()
        // A tap does nothing if the menu changes at that moment, such as when somebody comes nearby.
        if !app.buttons["Photo"].waitForNonExistence(timeout: 3) { app.buttons["Photo"].tap() }
        let photos = app.images.matching(identifier: "PXGGridLayout-Info"), photo = photos.firstMatch
        // With large text, what the system says about access fills the screen first.
        for _ in 0..<5 where !(photo.waitForExistence(timeout: 5) && photo.isHittable) { app.swipeUp() }
        XCTAssertTrue(photo.waitForExistence(timeout: 30))
        // While they still move from a swipe, a tap only stops them.
        wait(for: "the photos to stand still") {
            let before = photo.frame
            Thread.sleep(forTimeInterval: 0.3)
            return photo.frame == before
        }
        // A swipe can have put the first one below the button that closes Photos.
        let isClear = { (photo: XCUIElement) in photo.frame.midY > 160 }
        (isClear(photo) ? photo : photos.allElementsBoundByIndex.first { isClear($0) && $0.isHittable }!).tap()
        if arrives { XCTAssertTrue(app.staticTexts["Send to"].waitForExistence(timeout: 30)) }
    }
}
