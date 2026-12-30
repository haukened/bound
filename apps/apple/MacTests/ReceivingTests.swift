import LocalAuthentication
import SwiftUI
import XCTest
@testable import Bound

/// Receives files from `OtherDevice` with everything the app has, except its network.
@MainActor
final class ReceivingTests: XCTestCase {
    private let network = MemoryNetwork()
    private var phone: OtherDevice!
    private var model: AppModel!
    private var folder: URL!

    override func setUp() async throws {
        continueAfterFailure = false
        try await clear()
        folder = .temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)

        phone = try OtherDevice(setUpAs: "My iPhone")
        let vault = Vault(inbox: deviceInbox)
        try await phone.add(
            vault.prepareToJoin(), named: "My Mac",
            // Under a test profile, the key doesn't ask for anyone.
            sign: { try await vault.signChange($0, confirmed: LAContext()) }, save: { try await vault.finish($0, saving: $1) }
        )
        model = AppModel(makeLink: network.makeLink)
        await model.load()
        try phone.meetOthers(makeLink: network.makeLink)
        await wait(for: "keys to encrypt files with") { self.phone.hasPrekeys }
    }

    override func tearDown() async throws {
        model.nearby.stop()
        model.relay.stop()
        phone.stop()
        try FileManager.default.removeItem(at: folder)
        try await clear()
    }

    func testSaveDeclineAndSaveAutomatically() async throws {
        let photo = try write(3_000_000, as: "Photo.heic")
        _ = try phone.send(photo, mediaType: "image/heic")
        await wait(for: "the question") { self.model.files.waiting.count == 1 }
        XCTAssertFalse(exists("Photo.heic"), "Saved without asking")
        try await capture("50-waiting")
        await model.files.accept(model.files.waiting[0])
        await wait(for: "delivery") { self.phone.files[0].status == .delivered }
        XCTAssertEqual(try Data(contentsOf: saved("Photo.heic")), try Data(contentsOf: photo))
        let mark = try saved("Photo.heic").resourceValues(forKeys: [.quarantinePropertiesKey]).quarantineProperties
        XCTAssertNotNil(mark, "Not marked as coming from elsewhere")
        await wait(for: "the list") { self.model.files.all[0].status == .delivered }
        XCTAssertEqual(FolderInbox.place(of: model.files.all[0])?.lastPathComponent, "Photo.heic")

        _ = try phone.send(photo, mediaType: "image/heic")
        await wait(for: "the second question") { self.model.files.waiting.count == 1 }
        await model.files.decline(model.files.waiting[0])
        await wait(for: "the answer") { self.phone.files.contains { $0.status == .declined } }
        XCTAssertFalse(exists("Photo (2).heic"))

        FolderInbox.settings.set(true, forKey: FolderInbox.Setting.savesAutomatically)
        _ = try phone.send(photo, mediaType: "image/heic")
        await wait(for: "delivery without a question") { self.phone.files.count { $0.status == .delivered } == 2 }
        XCTAssertTrue(exists("Photo (2).heic"))
        await wait(for: "the list") { self.model.files.all.allSatisfy(\.status.isOver) }
        try await capture("51-files")
    }

    func testAMissingFolderKeepsTheFileUntilThereIsOne() async throws {
        FolderInbox.settings.set(true, forKey: FolderInbox.Setting.savesAutomatically)
        FolderInbox.settings.set(Data("gone".utf8), forKey: FolderInbox.Setting.folder)
        _ = try phone.send(write(2_000_000, as: "Lease.pdf"), mediaType: "application/pdf")
        await wait(for: "the file") { self.model.files.all.first.flatMap { self.model.files.moved[$0.id] } == 2_000_000 }
        try await Task.sleep(for: .seconds(1))
        XCTAssertEqual(phone.files[0].status, .waiting, "Told the sender that it's there")
        try await capture("52-missing")

        FolderInbox.settings.removeObject(forKey: FolderInbox.Setting.folder)
        model.nearby.updateTransfers()
        await wait(for: "delivery") { self.phone.files[0].status == .delivered }
        XCTAssertTrue(exists("Lease.pdf"))
    }

    func testAnsweringFromANotification() async throws {
        var opened = 0
        let notices = Notices(files: model.files) { opened += 1 }
        _ = try phone.send(write(1000, as: "Lease.pdf"), mediaType: "application/pdf")
        await wait(for: "the question") { self.model.files.waiting.count == 1 }
        let id = model.files.waiting[0].id.base64EncodedString()
        // A click on the notification itself only opens the window.
        await notices.choose("com.apple.UNNotificationDefaultActionIdentifier", for: id)
        XCTAssertEqual(opened, 1)
        XCTAssertEqual(model.files.waiting.count, 1)
        await notices.choose("save", for: id)
        await wait(for: "delivery") { self.phone.files[0].status == .delivered }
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
        await wait(for: "the news of the relay") { self.model.relay.status == .online }
        model.nearby.stop()
        model.relay.stop()

        let video = try write(70_000_000, as: "Holiday.mov")
        try phone.useOnlyRelay()
        _ = try phone.send(video, mediaType: "video/quicktime")
        await wait(for: "the relay to have it") { self.phone.files[0].relayCopy == .everything }
        phone.stop()

        await model.load()
        await wait(for: "the question") { self.model.files.waiting.count == 1 }
        XCTAssertEqual(model.reach(of: model.files.waiting[0]), .relay)
        await model.files.accept(model.files.waiting[0])
        await wait(for: "the file") { self.model.files.all[0].status == .delivered }
        XCTAssertEqual(try Data(contentsOf: saved("Holiday.mov")), try Data(contentsOf: video))
        XCTAssertEqual(phone.files[0].status, .waiting)

        // The iPhone learns of it later, and without the Mac.
        await wait(for: "the receipt to go") { self.model.files.all[0].relayCopy == .over }
        try await Task.sleep(for: .seconds(1))
        model.relay.stop()
        try phone.useOnlyRelay()
        await wait(for: "the receipt") { self.phone.files[0].status == .delivered }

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
        let first = try self.log().split(separator: "\n")
        XCTAssertTrue(first[0].hasPrefix("Bound 0.2.0, macOS "))
        XCTAssertEqual(first.count, 2)
        XCTAssertNotNil(first[1].firstMatch(of: /test During file-[0-9a-f]{6} 7$/))

        try DebugLog.start()
        log.notice("During", .file(id), .number(7))
        XCTAssertNotEqual(try self.log().split(separator: "\n")[1].suffix(20), first[1].suffix(20), "labels can't be matched across logs")
    }

    private func log() throws -> String { try String(contentsOf: XCTUnwrap(DebugLog.file), encoding: .utf8) }

    func testHearsThatItWasRemoved() async throws {
        await wait(for: "the other device") { !self.model.nearby.devices.isEmpty }
        try phone.removeOther()
        await wait(for: "the news") { if case .removed = self.model.stage { true } else { false } }
    }

    private func write(_ size: Int, as name: String) throws -> URL {
        let file = folder.appending(path: name)
        try Data((0..<size).map { UInt8(truncatingIfNeeded: $0 &* 31 &+ $0 >> 8) }).write(to: file)
        return file
    }

    private func saved(_ name: String) -> URL { FolderInbox.usual.appending(path: name) }
    private func exists(_ name: String) -> Bool { FileManager.default.fileExists(atPath: saved(name).path) }

    private func clear() async throws {
        try await Vault(inbox: deviceInbox).leave()
        FolderInbox.settings.removePersistentDomain(forName: "us.hauken.bound.\(profile!)")
        try? FileManager.default.removeItem(at: FolderInbox.usual)
        let folders = try FileManager.default.contentsOfDirectory(at: .applicationSupportDirectory, includingPropertiesForKeys: nil)
        for folder in folders where folder.lastPathComponent.hasPrefix("Bound-\(profile!)") { try FileManager.default.removeItem(at: folder) }
    }

    private func wait(for what: String, line: UInt = #line, _ isDone: () -> Bool) async {
        for _ in 0..<600 {
            if isDone() { return }
            try? await Task.sleep(for: .milliseconds(50))
        }
        XCTFail("Waited too long for \(what)", line: line)
    }

    /// Saves pictures of every screen in both appearances, if asked to.
    private func capture(_ name: String) async throws {
        guard ProcessInfo.processInfo.environment["SCREENSHOTS"] != nil, case .ready(let identity) = model.stage else { return }
        let screens: [(String, AnyView, CGSize)] = [
            ("files", AnyView(NavigationStack { FilesView(identity: identity) }), CGSize(width: 640, height: 560)),
            ("inbox", AnyView(InboxSetupView()), CGSize(width: 640, height: 560)),
            ("settings", AnyView(NavigationStack { SettingsView() }), CGSize(width: 640, height: 560)),
            ("menu", AnyView(MenuView(model: model)), CGSize(width: 360, height: 300)),
        ]
        let out = URL.temporaryDirectory.appending(path: "Screenshots")
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        for (screen, view, size) in screens {
            for dark in [false, true] {
                let window = NSWindow(contentRect: CGRect(origin: .zero, size: size), styleMask: [.titled, .closable, .fullSizeContentView], backing: .buffered, defer: false)
                window.isReleasedWhenClosed = false
                window.titlebarAppearsTransparent = true
                window.titleVisibility = .hidden
                window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
                window.contentView = NSHostingView(rootView: view.environment(model).environment(Updates { .init() }).tint(.boundLink).background(Color.boundBackground))
                window.orderFront(nil)
                try await Task.sleep(for: .milliseconds(700))
                let frame = window.contentView!.superview!
                let picture = frame.bitmapImageRepForCachingDisplay(in: frame.bounds)!
                frame.cacheDisplay(in: frame.bounds, to: picture)
                try picture.representation(using: .png, properties: [:])!.write(to: out.appending(path: "\(name)-\(screen)-\(dark ? "dark" : "light").png"))
                window.close()
            }
        }
        print("Screenshots in \(out.path)")
    }
}
