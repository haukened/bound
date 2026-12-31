import AVFoundation
import SQLite3
import UIKit
import XCTest

/// Gets files from `OtherDevice`, and looks for them where Photos and the Files app keep theirs.
@MainActor
final class ReceivingTests: AppTestCase {
    private let folder = URL.temporaryDirectory.appending(path: UUID().uuidString)
    /// The simulator keeps files from earlier tests, so each test has names of its own.
    private let tag = String(UUID().uuidString.prefix(6))
    /// Photos, the Files app and Bound each keep their files somewhere in here.
    private let simulator = URL(filePath: ProcessInfo.processInfo.environment["SIMULATOR_SHARED_RESOURCES_DIRECTORY"]!)
    private var mac: OtherDevice!

    override func setUp() async throws {
        try await super.setUp()
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        app.resetAuthorizationStatus(for: .photos)
    }

    override func tearDown() async throws {
        mac?.stop()
        try FileManager.default.removeItem(at: folder)
    }

    func testSaveDeclineAndSaveAutomatically() throws {
        mac = try pairWithMac()

        // Sent while nobody looks, and only saved when the owner says so.
        let photo = try writePhoto("Photo \(tag).jpg")
        _ = try mac.send(photo, mediaType: "image/jpeg")
        XCTAssertTrue(save(photo).waitForExistence(timeout: 30))
        XCTAssertTrue(app.staticTexts["Waiting"].exists)
        XCTAssertTrue(app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "Photo \(tag).jpg, My Mac, photo, ")).firstMatch.exists)
        capture("70-waiting")
        XCTAssertEqual(mac.files[0].status, .waiting)
        XCTAssertFalse(try inPhotos(photo))
        save(photo).tap()
        answerPhotos("Allow")
        wait(for: "delivery") { self.mac.files[0].status == .delivered }
        XCTAssertTrue(try inPhotos(photo), "Not the same bytes in Photos")
        XCTAssertEqual(try namesInPhotos(photo.lastPathComponent), 1)
        XCTAssertEqual(try inFiles(photo.lastPathComponent), nil)
        open(photo, "Received")
        XCTAssertTrue(app.staticTexts["Saved in Photos"].waitForExistence(timeout: 30))
        XCTAssertFalse(app.buttons["Open in Files"].exists)
        capture("71-in-photos")
        goBack()

        let video = try writeVideo("Video \(tag).mov")
        _ = try mac.send(video, mediaType: "video/quicktime")
        XCTAssertTrue(save(video).waitForExistence(timeout: 30))
        save(video).tap()
        wait(for: "the video") { self.mac.files[0].status == .delivered }
        XCTAssertTrue(try inPhotos(video), "Not the same bytes in Photos")

        // Not a picture, whatever the other device says.
        let fake = try write("Fake \(tag).heic", size: 1000)
        _ = try mac.send(fake, mediaType: "image/heic")
        XCTAssertTrue(save(fake).waitForExistence(timeout: 30))
        save(fake).tap()
        wait(for: "what Photos doesn't take") { self.mac.files[0].status == .delivered }
        XCTAssertEqual(try inFiles(fake.lastPathComponent), try Data(contentsOf: fake))
        open(fake, "Received")
        XCTAssertTrue(app.staticTexts["Saved in Files"].waitForExistence(timeout: 30))
        goBack()

        let lease = try write("Lease \(tag).pdf", size: 3_000_000)
        _ = try mac.send(lease, mediaType: "application/pdf")
        XCTAssertTrue(app.buttons["Decline \(lease.lastPathComponent)"].waitForExistence(timeout: 30))
        app.buttons["Decline \(lease.lastPathComponent)"].tap()
        wait(for: "the answer") { self.mac.files[0].status == .declined }
        XCTAssertTrue(app.staticTexts["Waiting"].waitForNonExistence(timeout: 30))
        XCTAssertNil(try inFiles(lease.lastPathComponent))

        app.tabBars.buttons["You"].tap()
        app.buttons["Settings"].tap()
        let automatic = app.switches["Save automatically"].firstMatch
        XCTAssertTrue(automatic.waitForExistence(timeout: 30))
        XCTAssertEqual(automatic.value as? String, "0")
        automatic.switches.firstMatch.tap()
        capture("72-settings")
        app.tabBars.buttons["Home"].tap()
        for name in [lease.lastPathComponent, "Lease \(tag) (2).pdf"] {
            _ = try mac.send(lease, mediaType: "application/pdf")
            wait(for: "delivery without a question") { self.mac.files[0].status == .delivered }
            XCTAssertEqual(try inFiles(name), try Data(contentsOf: lease))
        }
        capture("73-recent")
        open(lease, "Received")
        XCTAssertTrue(app.buttons["Share"].waitForExistence(timeout: 30))
        capture("74-in-files")
        openInFiles("Lease \(tag)", as: "75-files-app")
    }

    func testWithoutAccessToPhotos() throws {
        mac = try pairWithMac()
        let photo = try writePhoto("Refused \(tag).jpg")
        for name in [photo.lastPathComponent, "Refused \(tag) (2).jpg"] {
            _ = try mac.send(photo, mediaType: "image/jpeg")
            XCTAssertTrue(save(photo).waitForExistence(timeout: 30))
            save(photo).tap()
            if name == photo.lastPathComponent { answerPhotos("Don’t Allow") }
            wait(for: "delivery") { self.mac.files[0].status == .delivered }
            XCTAssertEqual(try inFiles(name), try Data(contentsOf: photo))
        }
        XCTAssertFalse(try inPhotos(photo))
        open(photo, "Received")
        XCTAssertTrue(app.staticTexts["Saved in Files"].waitForExistence(timeout: 30))
        XCTAssertTrue(app.buttons["Open in Files"].exists)
        capture("76-refused")
    }

    /// Bound is stopped when a file was just saved, and before anything says so.
    func testAFileIsSavedOnlyOnce() throws {
        app.launchEnvironment["BOUND_TEST_STOP"] = "1"
        mac = try pairWithMac()
        let photo = try writePhoto("Once \(tag).jpg")
        let lease = try write("Once \(tag).pdf", size: 3_000_000)
        for (file, type) in [(photo, "image/jpeg"), (lease, "application/pdf")] {
            _ = try mac.send(file, mediaType: type)
            XCTAssertTrue(save(file).waitForExistence(timeout: 30))
            save(file).tap()
            if file == photo { answerPhotos("Allow") }
            XCTAssertTrue(app.wait(for: .notRunning, timeout: 30))
            XCTAssertNotEqual(mac.files[0].status, .delivered)
            app.launchEnvironment["BOUND_TEST_STOP"] = nil
            app.launch()
            wait(for: "delivery") { self.mac.files[0].status == .delivered }
            app.terminate()
            app.launchEnvironment["BOUND_TEST_STOP"] = "1"
            app.launch()
        }
        XCTAssertTrue(try inPhotos(photo))
        XCTAssertEqual(try namesInPhotos(photo.lastPathComponent), 1)
        XCTAssertEqual(try inFiles(lease.lastPathComponent), try Data(contentsOf: lease))
        XCTAssertNil(try inFiles("Once \(tag) (2).pdf"))
    }

    /// It's saved whole in Files, whatever is in it, and only once if Bound is stopped at the worst moment.
    func testAFolder() throws {
        app.launchEnvironment["BOUND_TEST_STOP"] = "1"
        mac = try pairWithMac()
        let holiday = folder.appending(path: "Holiday \(tag)")
        try FileManager.default.createDirectory(at: holiday.appending(path: "Beach"), withIntermediateDirectories: true)
        let photo = try writePhoto("Sand \(tag).jpg")
        try FileManager.default.moveItem(at: photo, to: holiday.appending(path: "Beach/Sand \(tag).jpg"))
        try FileManager.default.createSymbolicLink(atPath: holiday.appending(path: "latest").path, withDestinationPath: "Beach")
        _ = try mac.send(folder: holiday)
        XCTAssertTrue(save(holiday).waitForExistence(timeout: 30))
        XCTAssertTrue(app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "Holiday \(tag), My Mac, folder, ")).firstMatch.exists)
        capture("77-folder-waiting")
        save(holiday).tap()
        XCTAssertTrue(app.wait(for: .notRunning, timeout: 30))
        XCTAssertNotEqual(mac.files[0].status, .delivered)
        app.launchEnvironment["BOUND_TEST_STOP"] = nil
        app.launch()
        wait(for: "delivery") { self.mac.files[0].status == .delivered }
        XCTAssertEqual(try inFiles("Holiday \(tag)/Beach/Sand \(tag).jpg"), try Data(contentsOf: holiday.appending(path: "Beach/Sand \(tag).jpg")))
        XCTAssertEqual(try inFiles("Holiday \(tag)/latest/Sand \(tag).jpg")?.isEmpty, false)
        XCTAssertNil(try inFiles("Holiday \(tag) (2)/Beach/Sand \(tag).jpg"))
        XCTAssertEqual(try namesInPhotos("Sand \(tag).jpg"), 0)
        open(holiday, "Received")
        XCTAssertTrue(app.staticTexts["Saved in Files"].waitForExistence(timeout: 30))
        capture("77-folder-saved")
        openInFiles("Holiday \(tag)", as: "77-folder-in-files")
    }

    func testAFileFromARemovedDevice() throws {
        mac = try pairWithMac()
        let lease = try write("Gone \(tag).pdf", size: 1000)
        _ = try mac.send(lease, mediaType: "application/pdf")
        XCTAssertTrue(save(lease).waitForExistence(timeout: 30))
        row("My Mac").tap()
        app.buttons["Remove"].tap()
        app.alerts.buttons["Remove"].tap()
        confirmIfAsked()
        XCTAssertTrue(app.staticTexts["Recent"].waitForExistence(timeout: 30))
        XCTAssertFalse(save(lease).exists)
        open(lease, "No longer available")
        XCTAssertFalse(app.buttons["Save"].exists)
        XCTAssertNil(try inFiles(lease.lastPathComponent))
    }

    /// The share sheet leaves what waits to the app, with the keys for it.
    func testTheShareSheetReceivesNothing() throws {
        mac = try pairWithMac()
        app.terminate()
        let photos = XCUIApplication(bundleIdentifier: "com.apple.mobileslideshow")
        photos.launch()
        if photos.buttons["Continue"].waitForExistence(timeout: 5) { photos.buttons["Continue"].tap() }
        XCTAssertTrue(photos.buttons["Select"].waitForExistence(timeout: 30))
        photos.buttons["Select"].tap()
        tapPhotos(1, in: photos)
        photos.buttons["Share"].firstMatch.tap()
        let bound = photos.cells["Bound"].firstMatch
        XCTAssertTrue(bound.waitForExistence(timeout: 30))
        bound.tap()
        XCTAssertTrue(photos.buttons.matching(NSPredicate(format: "label BEGINSWITH 'My Mac, Nearby'")).firstMatch.waitForExistence(timeout: 30))
        let lease = try write("Later \(tag).pdf", size: 1000)
        _ = try mac.send(lease, mediaType: "application/pdf")
        Thread.sleep(forTimeInterval: 5)
        XCTAssertEqual(mac.files[0].status, .waiting)
        photos.buttons["Cancel"].firstMatch.tap()
        photos.terminate()

        app.launch()
        XCTAssertTrue(save(lease).waitForExistence(timeout: 30))
        save(lease).tap()
        wait(for: "delivery") { self.mac.files[0].status == .delivered }
        XCTAssertEqual(try inFiles(lease.lastPathComponent), try Data(contentsOf: lease))
    }

    /// The Mac sends and goes away, and the iPhone has only a cellular network.
    func testReceiveThroughTheRelay() throws {
        try pairThroughRelay("RECEIVING_RELAY_CODE")
        let small = try write("Small \(tag).pdf", size: 1_000_000)
        try send(small)

        app.launch()
        XCTAssertTrue(save(small).waitForExistence(timeout: 30))
        save(small).tap()
        try waitForDelivery()
        XCTAssertEqual(try inFiles(small.lastPathComponent), try Data(contentsOf: small))
        app.tabBars.buttons["You"].tap()
        app.buttons["Settings"].tap()
        app.switches["Save automatically"].firstMatch.switches.firstMatch.tap()
        choose("Up to 50 MB")
        app.terminate()

        // One is above the limit, and doesn't hold up the other.
        app.launchEnvironment["BOUND_TEST_CELLULAR"] = "1"
        let large = try write("Large \(tag).pdf", size: 51_000_000), next = try write("Next \(tag).pdf", size: 1_000_000)
        try send(large)
        try send(next)
        app.launch()
        try waitForDelivery()
        XCTAssertEqual(try inFiles(next.lastPathComponent), try Data(contentsOf: next))
        open(large, "Waiting for Wi-Fi")
        XCTAssertTrue(app.buttons["Receive now"].waitForExistence(timeout: 30))
        capture("77-waiting-for-wifi")
        XCTAssertNil(try inFiles(large.lastPathComponent))

        // Without cellular use, nothing comes, however small it is.
        goBack()
        app.tabBars.buttons["You"].tap()
        app.buttons["Settings"].tap()
        choose("Off")
        let tiny = try write("Tiny \(tag).pdf", size: 1000)
        try send(tiny)
        app.tabBars.buttons["Home"].tap()
        open(tiny, "Waiting for Wi-Fi")
        XCTAssertFalse(app.buttons["Receive now"].exists)
        goBack()
        app.tabBars.buttons["You"].tap()
        choose("Up to 50 MB")
        try waitForDelivery()

        app.tabBars.buttons["Home"].tap()
        open(large, "Waiting for Wi-Fi")
        app.buttons["Receive now"].tap()
        XCTAssertTrue(app.staticTexts["Received"].waitForExistence(timeout: 60))
        XCTAssertEqual(try inFiles(large.lastPathComponent), try Data(contentsOf: large))
        wait(for: "every receipt") { self.mac.files.allSatisfy { $0.status == .delivered } }
    }

    /// iOS gets the parts of a file while Bound isn't there.
    func testDownloadWithBoundClosed() throws {
        let relay = try pairThroughRelay("CLOSED_RELAY_CODE", slowly: true)!
        defer { relay.stop() }
        app.launch()
        let first = try writeRandom("First \(tag).pdf", size: 130_000_000)
        try send(first)
        XCTAssertTrue(save(first).waitForExistence(timeout: 60))
        relay.startAfresh()
        // The owner leaves at once.
        save(first).tap()
        XCUIDevice.shared.press(.home)
        try waitForDelivery(atMost: 120)
        XCTAssertNotEqual(app.state, .runningForeground)
        XCTAssertEqual(try inFiles(first.lastPathComponent), try Data(contentsOf: first))
        XCTAssertEqual(relay.asked.map { $0.suffix(2) }, ["/1", "/2"])

        // Bound isn't even running while the rest comes.
        app.activate()
        let second = try writeRandom("Second \(tag).pdf", size: 130_000_000)
        try send(second)
        XCTAssertTrue(save(second).waitForExistence(timeout: 60))
        relay.startAfresh(bytesPerSecond: 15_000_000)
        save(second).tap()
        open(second, "Receiving")
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label ENDSWITH ' MB of 130 MB'")).firstMatch.waitForExistence(timeout: 30))
        capture("78-receiving")
        wait(for: "some of the last part") { relay.passed(2) > 5_000_000 }
        app.terminate()
        // iOS can start Bound as soon as the last byte is there, and then Bound would tell the Mac.
        relay.refuseConnections()
        wait(for: "the rest of it", atMost: 60) { relay.passed(2) > 130_000_000 - 64 << 20 }
        // What has passed also arrives.
        Thread.sleep(forTimeInterval: 0.5)
        relay.turn(off: true)

        // It's put together without the relay, and the Mac hears of it later. iOS decides when it starts Bound
        // for that, which can be within seconds. Until then there's no file, and never a part of one.
        Thread.sleep(forTimeInterval: 3)
        if let early = try inFiles(second.lastPathComponent) { XCTAssertEqual(early, try Data(contentsOf: second)) }
        app.launch()
        open(second, "Received", atMost: 60)
        XCTAssertEqual(try inFiles(second.lastPathComponent), try Data(contentsOf: second))
        XCTAssertNotEqual(mac.files.first { $0.name == second.lastPathComponent }?.status, .delivered)
        relay.turn(off: false)
        app.terminate()
        app.launch()
        try waitForDelivery()
        XCTAssertEqual(relay.asked.map { $0.suffix(2) }, ["/1", "/2"], "Nothing came twice")
    }

    func testTroubleWithDownloads() throws {
        let relay = try pairThroughRelay("TROUBLE_RELAY_CODE", slowly: true)!
        defer { relay.stop() }
        // Too little space. Nothing is left behind, and it comes once there's enough.
        app.launchEnvironment["BOUND_TEST_FREE"] = "20000000"
        app.launch()
        let large = try writeRandom("Large \(tag).pdf", size: 70_000_000)
        try send(large)
        XCTAssertTrue(save(large).waitForExistence(timeout: 60))
        relay.startAfresh(breaksOff: 2)
        save(large).tap()
        open(large, "Not saved, 118.2 MB needed")
        capture("79-too-little-space")
        XCTAssertEqual(relay.asked, [])
        XCTAssertEqual(try arriving(), [])
        app.terminate()

        // The connection breaks off in the second part, which is all that comes again.
        app.launchEnvironment["BOUND_TEST_FREE"] = nil
        app.launch()
        // It's offered again.
        XCTAssertTrue(save(large).waitForExistence(timeout: 60))
        save(large).tap()
        try waitForDelivery(atMost: 180)
        XCTAssertEqual(try inFiles(large.lastPathComponent), try Data(contentsOf: large))
        XCTAssertEqual(relay.asked.map { $0.suffix(2) }, ["/1", "/2", "/2"])

        // What comes from another address doesn't count, even if it's right.
        let moved = try writeRandom("Moved \(tag).pdf", size: 3_000_000)
        try send(moved)
        XCTAssertTrue(save(moved).waitForExistence(timeout: 60))
        relay.startAfresh()
        relay.redirect(1)
        save(moved).tap()
        try waitForDelivery(atMost: 180)
        XCTAssertEqual(try inFiles(moved.lastPathComponent), try Data(contentsOf: moved))
        XCTAssertEqual(relay.asked.map { $0.split(separator: "/").last }, ["1", "1?elsewhere", "1"])

        // Someone changes a byte, each time.
        let changed = try writeRandom("Changed \(tag).pdf", size: 3_000_000)
        try send(changed)
        XCTAssertTrue(save(changed).waitForExistence(timeout: 60))
        relay.startAfresh(damages: 1, times: 9)
        save(changed).tap()
        open(changed, "Not received, file damaged", atMost: 90)
        XCTAssertEqual(relay.asked.count, 2)
        XCTAssertNil(try inFiles(changed.lastPathComponent))
        XCTAssertEqual(try arriving(), [])
        wait(for: "the Mac to hear") { self.mac.files.first { $0.name == changed.lastPathComponent }?.status == .failed(problem: .damaged) }
    }

    func testCellularRule() {
        defer { CellularRule.settings?.removeObject(forKey: CellularRule.setting) }
        func allowed(_ rule: CellularRule, _ size: UInt64, _ transfer: Data = Data([1])) -> Bool {
            CellularRule.settings?.set(rule.rawValue, forKey: CellularRule.setting)
            return CellularRule.allows(transfer, size: size)
        }
        CellularRule.settings?.removeObject(forKey: CellularRule.setting)
        XCTAssertTrue(CellularRule.allows(Data([1]), size: 200_000_000))
        XCTAssertFalse(CellularRule.allows(Data([1]), size: 200_000_001))
        XCTAssertTrue(allowed(.always, .max))
        XCTAssertFalse(allowed(.never, 1))
        XCTAssertFalse(allowed(.upTo50MB, 50_000_001))
        let chosen = Data(UUID().uuidString.utf8)
        CellularRule.makeException(for: chosen)
        XCTAssertTrue(allowed(.upTo50MB, 50_000_001, chosen))
        XCTAssertFalse(allowed(.never, 1, chosen), "Off means off")
    }

    // MARK: Steps

    /// Pairs with a Mac that then uses only the relay. The app isn't running afterwards.
    @discardableResult
    private func pairThroughRelay(_ code: String, slowly: Bool = false) throws -> SlowRelay? {
        let environment = ProcessInfo.processInfo.environment
        guard let address = environment["BOUND_TEST_RELAY"], let code = environment[code] else { throw XCTSkip("Run it with with-relay.sh.") }
        let relay = slowly ? try SlowRelay(to: address) : nil
        app.launchEnvironment["BOUND_TEST_RELAY"] = relay?.address ?? address
        mac = try pairWithMac()
        add(relay: code, to: mac)
        app.tabBars.buttons["You"].tap()
        XCTAssertTrue(app.buttons["Relay, Online"].waitForExistence(timeout: 30))
        // The Mac can only send through the relay with keys that the iPhone left there.
        app.terminate()
        try mac.useOnlyRelay()
        return relay
    }

    private func save(_ file: URL) -> XCUIElement { app.buttons["Save \(file.lastPathComponent)"] }

    private func open(_ file: URL, _ status: String, atMost seconds: TimeInterval = 30) {
        let row = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "\(file.lastPathComponent), \(status)")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: seconds))
        for _ in 0..<4 where !row.isHittable { app.swipeUp() }
        row.tap()
        XCTAssertTrue(app.staticTexts[status].waitForExistence(timeout: 30))
    }

    private func openInFiles(_ name: String, as picture: String) {
        let files = XCUIApplication(bundleIdentifier: "com.apple.DocumentsApp")
        let shown = files.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", name)).firstMatch
        // When Files takes seconds to start, it sometimes forgets what to show, and the owner has to tap again.
        var isShown = false
        for _ in 0..<3 where !isShown {
            if files.state == .runningForeground {
                app.activate()
                // While Bound still moves in, a tap would hit something else.
                Thread.sleep(forTimeInterval: 2)
            }
            app.buttons["Open in Files"].tap()
            XCTAssertTrue(files.wait(for: .runningForeground, timeout: 30))
            isShown = shown.waitForExistence(timeout: 15)
        }
        capture(picture)
        XCTAssertTrue(isShown)
        files.terminate()
    }

    private func goBack() { app.navigationBars.buttons.firstMatch.tap() }

    private func answerPhotos(_ answer: String) {
        let button = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons[answer].firstMatch
        XCTAssertTrue(button.waitForExistence(timeout: 30))
        capture("photos-access")
        button.tap()
    }

    private func choose(_ rule: String) {
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Cellular use'")).firstMatch.tap()
        XCTAssertTrue(app.buttons[rule].waitForExistence(timeout: 30))
        app.buttons[rule].tap()
        XCTAssertTrue(app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Cellular use' AND label ENDSWITH %@", rule)).firstMatch.waitForExistence(timeout: 30))
    }

    private func send(_ file: URL) throws {
        let sent = try mac.send(file, mediaType: "application/pdf")
        wait(for: "the relay to have it", atMost: 120) { self.mac.files.first { $0.id == sent.id }?.relayCopy == .everything }
    }

    /// Of the last file that was sent.
    private func waitForDelivery(atMost seconds: TimeInterval = 30) throws {
        wait(for: "delivery", atMost: seconds) { self.mac.files.max { $0.createdAt < $1.createdAt }?.status == .delivered }
    }

    // MARK: Files

    private func write(_ name: String, size: Int) throws -> URL {
        let file = folder.appending(path: name)
        let seed = Int.random(in: 1..<1000)
        try Data((0..<size).map { UInt8(truncatingIfNeeded: ($0 &* 31 &+ $0 >> 8) ^ seed) }).write(to: file)
        return file
    }

    private func writeRandom(_ name: String, size: Int) throws -> URL {
        let file = folder.appending(path: name)
        var data = Data(count: size)
        data.withUnsafeMutableBytes { arc4random_buf($0.baseAddress, size) }
        try data.write(to: file)
        return file
    }

    /// What's left of files on their way to this test's app.
    private func arriving() throws -> [String] {
        let groups = simulator.appending(path: "Containers/Shared/AppGroup")
        for group in try FileManager.default.contentsOfDirectory(at: groups, includingPropertiesForKeys: nil) {
            let folder = group.appending(path: "Bound-\(app.launchEnvironment["BOUND_PROFILE"]!)/Arriving")
            if let files = try? FileManager.default.contentsOfDirectory(atPath: folder.path) { return files }
        }
        return []
    }

    private func picture(_ part: CGFloat = 0) -> UIImage {
        UIGraphicsImageRenderer(size: CGSize(width: 320, height: 240)).image { context in
            UIColor(hue: .random(in: 0...1), saturation: 0.6, brightness: 0.9, alpha: 1).setFill()
            context.fill(CGRect(x: 0, y: 0, width: 320, height: 240))
            UIColor.white.setFill()
            context.fill(CGRect(x: 280 * part, y: .random(in: 0...200), width: 40, height: 40))
        }
    }

    private func writePhoto(_ name: String) throws -> URL {
        let file = folder.appending(path: name)
        try picture().jpegData(compressionQuality: 0.9)!.write(to: file)
        return file
    }

    private func writeVideo(_ name: String) throws -> URL {
        let file = folder.appending(path: name)
        let writer = try AVAssetWriter(outputURL: file, fileType: .mov)
        let input = AVAssetWriterInput(mediaType: .video, outputSettings: [AVVideoCodecKey: AVVideoCodecType.h264, AVVideoWidthKey: 320, AVVideoHeightKey: 240])
        let frames = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: nil)
        writer.add(input)
        XCTAssertTrue(writer.startWriting())
        writer.startSession(atSourceTime: .zero)
        for number in 0..<30 {
            var buffer: CVPixelBuffer?
            CVPixelBufferCreate(nil, 320, 240, kCVPixelFormatType_32ARGB, nil, &buffer)
            CVPixelBufferLockBaseAddress(buffer!, [])
            memset(CVPixelBufferGetBaseAddress(buffer!), Int32(number * 8), CVPixelBufferGetDataSize(buffer!))
            CVPixelBufferUnlockBaseAddress(buffer!, [])
            while !input.isReadyForMoreMediaData { Thread.sleep(forTimeInterval: 0.01) }
            frames.append(buffer!, withPresentationTime: CMTime(value: CMTimeValue(number), timescale: 30))
        }
        input.markAsFinished()
        let done = expectation(description: "the video")
        writer.finishWriting { done.fulfill() }
        wait(for: [done], timeout: 30)
        XCTAssertEqual(writer.status, .completed)
        return file
    }

    /// Whether Photos has a file with the same bytes.
    private func inPhotos(_ file: URL) throws -> Bool {
        let wanted = try Data(contentsOf: file)
        let all = FileManager.default.enumerator(at: simulator.appending(path: "Media/DCIM"), includingPropertiesForKeys: [.fileSizeKey])
        for case let photo as URL in all! where try photo.resourceValues(forKeys: [.fileSizeKey]).fileSize == wanted.count {
            if try Data(contentsOf: photo) == wanted { return true }
        }
        return false
    }

    /// How many items in Photos came with this name.
    private func namesInPhotos(_ name: String) throws -> Int {
        var database: OpaquePointer?, query: OpaquePointer?
        defer { sqlite3_finalize(query); sqlite3_close(database) }
        let path = simulator.appending(path: "Media/PhotoData/Photos.sqlite").path
        XCTAssertEqual(sqlite3_open_v2(path, &database, SQLITE_OPEN_READONLY, nil), SQLITE_OK)
        XCTAssertEqual(sqlite3_prepare_v2(database, "SELECT COUNT(*) FROM ZADDITIONALASSETATTRIBUTES WHERE ZORIGINALFILENAME = ?", -1, &query, nil), SQLITE_OK)
        sqlite3_bind_text(query, 1, name, -1, unsafeBitCast(-1, to: sqlite3_destructor_type.self))
        XCTAssertEqual(sqlite3_step(query), SQLITE_ROW)
        return Int(sqlite3_column_int(query, 0))
    }

    /// What the Bound folder has under this name.
    private func inFiles(_ name: String) throws -> Data? {
        let apps = simulator.appending(path: "Containers/Data/Application")
        for app in try FileManager.default.contentsOfDirectory(at: apps, includingPropertiesForKeys: nil) {
            if let data = try? Data(contentsOf: app.appending(path: "Documents/\(name)")) { return data }
        }
        return nil
    }
}
