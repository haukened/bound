import XCTest
@testable import Bound

/// Receives files from `OtherDevice` with everything the app has, except its network.
final class ReceivingTests: TwoDevicesTestCase {
    func testSaveDeclineAndSaveAutomatically() async throws {
        let photo = try write(3_000_000, as: "Photo.heic")
        _ = try phone.send(photo, mediaType: "image/heic")
        try await wait(for: "the question") { self.model.files.waiting.count == 1 }
        XCTAssertFalse(exists("Photo.heic"), "Saved without asking")
        try await capture("50-waiting")
        await model.files.accept(model.files.waiting[0])
        try await wait(for: "delivery") { self.phone.files.first?.status == .delivered }
        XCTAssertEqual(try Data(contentsOf: saved("Photo.heic")), try Data(contentsOf: photo))
        let mark = try saved("Photo.heic").resourceValues(forKeys: [.quarantinePropertiesKey]).quarantineProperties
        XCTAssertNotNil(mark, "Not marked as coming from elsewhere")
        try await wait(for: "the list") { self.model.files.all.first?.status == .delivered }
        XCTAssertEqual(FolderInbox.place(of: model.files.all[0])?.lastPathComponent, "Photo.heic")

        _ = try phone.send(photo, mediaType: "image/heic")
        try await wait(for: "the second question") { self.model.files.waiting.count == 1 }
        await model.files.decline(model.files.waiting[0])
        try await wait(for: "the answer") { self.phone.files.contains { $0.status == .declined } }
        XCTAssertFalse(exists("Photo (2).heic"))

        FolderInbox.settings.set(true, forKey: FolderInbox.Setting.savesAutomatically)
        _ = try phone.send(photo, mediaType: "image/heic")
        try await wait(for: "delivery without a question") { self.phone.files.count { $0.status == .delivered } == 2 }
        XCTAssertTrue(exists("Photo (2).heic"))
        try await wait(for: "the list") { self.model.files.all.allSatisfy(\.status.isOver) }
        try await capture("51-files")
    }

    func testAMissingFolderKeepsTheFileUntilThereIsOne() async throws {
        FolderInbox.settings.set(true, forKey: FolderInbox.Setting.savesAutomatically)
        FolderInbox.settings.set(Data("gone".utf8), forKey: FolderInbox.Setting.folder)
        _ = try phone.send(write(2_000_000, as: "Lease.pdf"), mediaType: "application/pdf")
        try await wait(for: "the file") { self.model.files.all.first.flatMap { self.model.files.moved[$0.id] } == 2_000_000 }
        try await Task.sleep(for: .seconds(1))
        XCTAssertEqual(phone.files[0].status, .waiting, "Told the sender that it's there")
        try await capture("52-missing")

        FolderInbox.settings.removeObject(forKey: FolderInbox.Setting.folder)
        model.nearby.updateTransfers()
        try await wait(for: "delivery") { self.phone.files.first?.status == .delivered }
        XCTAssertTrue(exists("Lease.pdf"))
    }

    /// The connection breaks when the Mac asks for the file, so that not a byte of it comes.
    func testAFileThatNeverBeganGoesOnOverTheOtherConnection() async throws {
        try await beAsked()
        XCTAssertEqual(network.connections, 2)
        network.breaksNext = true
        await model.files.accept(model.files.waiting[0])
        try await wait(for: "the break") { self.network.connections == 1 }
        try await wait(for: "delivery at once", seconds: 3) { self.phone.files.first?.status == .delivered }
        XCTAssertTrue(exists("Lease.pdf"))
    }

    func testAFileThatNeverBeganGoesOnOverANewConnection() async throws {
        try await beAsked()
        network.breaksNext = true
        await model.files.accept(model.files.waiting[0])
        try await wait(for: "the break") { !self.network.breaksNext }
        network.breakAll()
        XCTAssertEqual(network.connections, 0)
        XCTAssertEqual(phone.files[0].status, .waiting)
        try await wait(for: "delivery") { self.phone.files.first?.status == .delivered }
        XCTAssertTrue(exists("Lease.pdf"))
    }

    private func beAsked() async throws {
        _ = try phone.send(write(2_000_000, as: "Lease.pdf"), mediaType: "application/pdf")
        try await wait(for: "the question") { self.model.files.waiting.count == 1 }
        // The offer comes on both connections. After that they're quiet.
        try await Task.sleep(for: .seconds(1))
    }

    func testAnsweringFromANotification() async throws {
        var opened = 0
        let notices = Notices(files: model.files) { opened += 1 }
        _ = try phone.send(write(1000, as: "Lease.pdf"), mediaType: "application/pdf")
        try await wait(for: "the question") { self.model.files.waiting.count == 1 }
        let id = model.files.waiting[0].id.base64EncodedString()
        // A click on the notification itself only opens the window.
        await notices.choose("com.apple.UNNotificationDefaultActionIdentifier", for: id)
        XCTAssertEqual(opened, 1)
        XCTAssertEqual(model.files.waiting.count, 1)
        await notices.choose("save", for: id)
        try await wait(for: "delivery") { self.phone.files.first?.status == .delivered }
        // An old notification can't undo it.
        await notices.choose("decline", for: id)
        XCTAssertEqual(phone.files[0].status, .delivered)
        XCTAssertTrue(exists("Lease.pdf"))
    }

    func testAFileIsSavedOnlyOnce() throws {
        for _ in 0..<2 {
            let file = try write(10, as: "arrived")
            try deviceInbox.place(ArrivedFile(transfer: Data([1]), path: file.path, name: "Lease.pdf"))
        }
        XCTAssertTrue(exists("Lease.pdf"))
        XCTAssertFalse(exists("Lease (2).pdf"))
    }

    /// The Mac sleeps while the iPhone sends, and the iPhone is gone when it wakes.
    func testReceiveThroughTheRelay() async throws {
        guard let code = ProcessInfo.processInfo.environment["RELAY_CODE"] else { throw XCTSkip("Run it with with-relay.sh.") }
        // It's public once it's in a bug report, so whatever happens here must not name anything.
        try DebugLog.start()
        try await phone.useRelay(code)
        try await wait(for: "the news of the relay") { self.model.relay.status == .online }
        model.nearby.stop()
        model.relay.stop()

        let video = try write(70_000_000, as: "Holiday.mov")
        try phone.useOnlyRelay()
        _ = try phone.send(video, mediaType: "video/quicktime")
        try await wait(for: "the relay to have it") { self.phone.files.first?.relayCopy == .everything }
        phone.stop()

        await model.load()
        try await wait(for: "the question") { self.model.files.waiting.count == 1 }
        XCTAssertEqual(model.reach(of: model.files.waiting[0]), .relay)
        await model.files.accept(model.files.waiting[0])
        try await wait(for: "the file") { self.model.files.all.first?.status == .delivered }
        XCTAssertEqual(try Data(contentsOf: saved("Holiday.mov")), try Data(contentsOf: video))
        XCTAssertEqual(phone.files[0].status, .waiting)

        // The iPhone learns of it later, and without the Mac.
        try await wait(for: "the receipt to go") { self.model.files.all.first?.relayCopy == .over }
        try await Task.sleep(for: .seconds(1))
        model.relay.stop()
        try phone.useOnlyRelay()
        try await wait(for: "the receipt") { self.phone.files.first?.status == .delivered }

        let entries = try log()
        let file = model.files.all[0]
        for expected in ["relay Connected", "nearby Knows the device", "files Receiving file-", "delivered"] {
            XCTAssertTrue(entries.contains(expected), "\(expected) isn't in the log:\n\(entries)")
        }
        let ids = [file.id, file.device].flatMap { [$0.map { String(format: "%02x", $0) }.joined(), $0.base64EncodedString()] }
        for secret in ["Holiday", ".mov", "My iPhone", "My Mac", "relay.example", "127.0.0.1", "localhost", code, NSUserName(), folder.path, "/"] + ids {
            XCTAssertFalse(entries.localizedCaseInsensitiveContains(secret), "\(secret) is in the log:\n\(entries)")
        }
        XCTAssertNil(entries.firstMatch(of: /\d+\.\d+\.\d+\.\d+/), entries)
    }

    func testTheLogStopsAndStartsAfresh() throws {
        let log = Log("test"), id = Data([1, 2, 3])
        log.notice("Before")
        XCTAssertNil(DebugLog.file)
        try DebugLog.start()
        XCTAssertTrue(DebugLog.isOn)
        log.notice("During", .file(id), .number(7))
        try DebugLog.stop()
        XCTAssertFalse(DebugLog.isOn)
        log.notice("After")
        // The rest of the app writes to the same log whenever it has something to say.
        func own() throws -> [Substring] {
            let lines = try self.log().split(separator: "\n")
            return [lines[0]] + lines.dropFirst().filter { $0.split(separator: " ")[1] == "test" }
        }
        let first = try own()
        // The tests have the version of the app.
        let version = try XCTUnwrap(Bundle(for: Self.self).infoDictionary?["CFBundleShortVersionString"] as? String)
        XCTAssertTrue(first[0].hasPrefix("Bound \(version) ("), String(first[0]))
        XCTAssertEqual(first.count, 2)
        XCTAssertNotNil(first[1].firstMatch(of: /test During file-[0-9a-f]{6} 7$/))

        try DebugLog.start()
        log.notice("During", .file(id), .number(7))
        XCTAssertNotEqual(try own()[1].suffix(20), first[1].suffix(20), "labels can't be matched across logs")
    }

    private func log() throws -> String { try String(contentsOf: XCTUnwrap(DebugLog.file), encoding: .utf8) }

    func testHearsThatItWasRemoved() async throws {
        try await wait(for: "the other device") { !self.model.nearby.devices.isEmpty }
        try phone.removeOther()
        try await wait(for: "the news") { if case .removed = self.model.stage { true } else { false } }
    }
}
