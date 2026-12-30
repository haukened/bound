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
        app.buttons["Open in Files"].tap()
        let files = XCUIApplication(bundleIdentifier: "com.apple.DocumentsApp")
        XCTAssertTrue(files.wait(for: .runningForeground, timeout: 30))
        XCTAssertTrue(files.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", "Lease \(tag)")).firstMatch.waitForExistence(timeout: 30))
        capture("75-files-app")
        files.terminate()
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
        photos.images.matching(identifier: "PXGGridLayout-Info").firstMatch.tap()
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
        let environment = ProcessInfo.processInfo.environment
        guard let relay = environment["BOUND_TEST_RELAY"], let code = environment["RECEIVING_RELAY_CODE"] else {
            throw XCTSkip("Run it with with-relay.sh.")
        }
        app.launchEnvironment["BOUND_TEST_RELAY"] = relay
        mac = try pairWithMac()
        // Not an async test, or the main queue would stand still, and with it the Mac.
        let added = expectation(description: "the relay")
        Task {
            try await mac.useRelay(code)
            added.fulfill()
        }
        wait(for: [added], timeout: 30)
        app.tabBars.buttons["You"].tap()
        XCTAssertTrue(app.buttons["Relay, Online"].waitForExistence(timeout: 30))
        // The Mac can only send through the relay with keys that the iPhone left there.
        app.terminate()
        try mac.useOnlyRelay()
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

    private func save(_ file: URL) -> XCUIElement { app.buttons["Save \(file.lastPathComponent)"] }

    private func open(_ file: URL, _ status: String) {
        let row = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "\(file.lastPathComponent), \(status)")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 30))
        for _ in 0..<4 where !row.isHittable { app.swipeUp() }
        row.tap()
        XCTAssertTrue(app.staticTexts[status].waitForExistence(timeout: 30))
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
        wait(for: "the relay to have it") { self.mac.files.first { $0.id == sent.id }?.relayCopy == .everything }
    }

    /// Of the last file that was sent.
    private func waitForDelivery() throws {
        wait(for: "delivery") { self.mac.files.max { $0.createdAt < $1.createdAt }?.status == .delivered }
    }

    // MARK: Files

    private func write(_ name: String, size: Int) throws -> URL {
        let file = folder.appending(path: name)
        let seed = Int.random(in: 1..<1000)
        try Data((0..<size).map { UInt8(truncatingIfNeeded: ($0 &* 31 &+ $0 >> 8) ^ seed) }).write(to: file)
        return file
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
