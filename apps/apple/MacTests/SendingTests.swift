import SwiftUI
import UserNotifications
import XCTest
@testable import Bound

/// Sends files to `OtherDevice` with everything the app has, except its network.
final class SendingTests: TwoDevicesTestCase {
    private var toSend: ToSend!
    private var timesShown = 0
    private var receiver: DeviceInfo { identity.receivers[0] }

    override func setUp() async throws {
        try await super.setUp()
        FolderInbox.settings.set(true, forKey: FolderInbox.Setting.isChosen)
        toSend = ToSend(model: model) { self.timesShown += 1 }
        try await wait(for: "the other device") { !self.model.nearby.devices.isEmpty }
        // The Mac gets its keys in the same exchange, though not at the same moment.
        try await Task.sleep(for: .seconds(1))
    }

    func testSendSeveralFiles() async throws {
        let lease = try write(3_000_000, as: "Lease.pdf"), notes = try write(0, as: "Notes.txt")
        await toSend.add([lease, notes])
        XCTAssertEqual(timesShown, 1)
        let picked = try XCTUnwrap(toSend.picked.first)
        XCTAssertEqual(picked.files.map(\.name), ["Lease.pdf", "Notes.txt"])
        XCTAssertEqual(picked.files.map(\.size), [3_000_000, 0])
        XCTAssertEqual(picked.files[0].type.preferredMIMEType, "application/pdf")
        try await capture("60", [("send-to", screen(picked.files), sheet), ("drop", AnyView(DropHint()), sheet)])

        for file in picked.files {
            guard case .sent = await model.files.send(file, to: .device(receiver), for: 3600) else { return XCTFail("Not sent") }
        }
        toSend.finish(picked.id)
        XCTAssertTrue(toSend.picked.isEmpty)
        try await wait(for: "both offers") { self.phone.files.count { $0.status == .waiting } == 2 }
        try await capture("61", listed + [("sending", fileScreen("Lease.pdf"), sheet)])

        // Each goes its own way.
        try phone.accept(phone.files.first { $0.name == "Lease.pdf" }!)
        try phone.decline(phone.files.first { $0.name == "Notes.txt" }!)
        try await wait(for: "both answers") { self.sent("Lease.pdf")?.status == .delivered && self.sent("Notes.txt")?.status == .declined }
        XCTAssertEqual(phone.content(of: "Lease.pdf"), try Data(contentsOf: lease))
        XCTAssertNil(phone.content(of: "Notes.txt"))
        try await capture("62", listed + [("delivered", fileScreen("Lease.pdf"), sheet)])
    }

    /// Not even when the owner chose **Update**.
    func testNoUpdateWhileFilesGoOut() async throws {
        XCTAssertEqual(update, .install)
        let video = folder.appending(path: "Holiday.mov")
        try Data(count: 100_000_000).write(to: video)
        let adding = Task { await toSend.add([video]) }
        while !toSend.isBusy { await Task.yield() }
        await adding.value
        let picked = try XCTUnwrap(toSend.picked.first)
        XCTAssertEqual(update, .wait, "Send to is open")

        let encrypting = Task { await model.files.send(picked.files[0], to: .device(receiver), for: 3600) }
        try await wait(for: "the encryption") { self.model.files.isPreparing }
        toSend.finish(picked.id)
        XCTAssertEqual(update, .wait, "It's being encrypted")
        _ = await encrypting.value
        // Nothing would be lost while the other device makes up its mind.
        try await wait(for: "the offer") { self.phone.files.contains { $0.status == .waiting } }
        XCTAssertEqual(update, .install)

        try phone.accept(phone.files[0])
        try await wait(for: "the first bytes") { self.moved > 0 }
        XCTAssertEqual(sent("Holiday.mov")?.status, .waiting)
        XCTAssertEqual(update, .wait, "It's on its way")
        try await wait(for: "the end") { self.sent("Holiday.mov")?.status == .delivered }
        XCTAssertEqual(update, .install)
    }

    /// The other device may be back in a moment, but Bound doesn't wait for it until the file expires.
    func testAnUpdateWaitsOnlyForAShortPause() async throws {
        let video = folder.appending(path: "Holiday.mov")
        try Data(count: 200_000_000).write(to: video)
        try await send(video)
        try await wait(for: "the offer") { self.phone.files.contains { $0.status == .waiting } }
        try phone.accept(phone.files[0])
        try await wait(for: "the first bytes") { self.moved > 0 }

        network.breakAll()
        let before = moved
        try await wait(for: "the file to go on") {
            XCTAssertEqual(self.update, .wait, "It's only a pause")
            return self.moved > before + 10_000_000
        }

        phone.stop()
        try await wait(for: "the other device to go") { self.model.nearby.devices.isEmpty }
        XCTAssertEqual(update, .wait)
        try await wait(for: "the end of the wait") { self.update == .install }
        XCTAssertEqual(sent("Holiday.mov")?.status, .waiting)
        XCTAssertGreaterThan(moved, 0)
    }

    func testAPictureHasAThumbnail() async throws {
        let picture = NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: 1200, pixelsHigh: 900, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
        )!
        let file = folder.appending(path: "Photo.png")
        try picture.representation(using: .png, properties: [:])!.write(to: file)
        await toSend.add([file])
        let thumbnail = try XCTUnwrap(toSend.picked.first?.files[0].thumbnail)
        XCTAssertLessThanOrEqual(thumbnail.count, 64 * 1024)
        XCTAssertEqual(thumbnail.prefix(2), Data([0xff, 0xd8]), "Not a JPEG")
        toSend.finish(toSend.picked[0].id)
    }

    func testAFolderOrAnUnreadableFileSendsNothing() async throws {
        let file = try write(10, as: "Lease.pdf"), inner = folder.appending(path: "Papers")
        try FileManager.default.createDirectory(at: inner, withIntermediateDirectories: true)
        await toSend.add([file, inner])
        XCTAssertEqual(model.problem?.title, "Not sent, folders can't be sent")
        XCTAssertTrue(toSend.picked.isEmpty)

        model.problem = nil
        await toSend.add([file, folder.appending(path: "Gone.pdf")])
        XCTAssertEqual(model.problem?.title, "Not sent, file can't be read")
        XCTAssertTrue(toSend.picked.isEmpty)

        model.problem = nil
        try FileManager.default.setAttributes([.posixPermissions: 0], ofItemAtPath: file.path)
        await toSend.add([file])
        XCTAssertEqual(model.problem?.title, "Not sent, file can't be read")
        XCTAssertTrue(toSend.picked.isEmpty)
        XCTAssertTrue(model.files.all.isEmpty)
    }

    func testDroppedFiles() async throws {
        let original = try write(10, as: "Lease.pdf")
        // An app such as Photos has only the content.
        let photo = NSItemProvider()
        photo.suggestedName = "Beach"
        photo.registerDataRepresentation(forTypeIdentifier: "public.jpeg", visibility: .all) { done in
            done(Data([1, 2, 3]), nil)
            return nil
        }
        await toSend.add([NSItemProvider(object: original as NSURL), photo])
        let files = try XCTUnwrap(toSend.picked.first?.files)
        XCTAssertEqual(files[0].url.standardizedFileURL, original.standardizedFileURL)
        XCTAssertTrue(files[1].name.hasPrefix("Beach"), files[1].name)
        XCTAssertEqual(try Data(contentsOf: files[1].url), Data([1, 2, 3]))

        // Bound keeps no copy, and never touches the original.
        toSend.finish(toSend.picked[0].id)
        XCTAssertFalse(FileManager.default.fileExists(atPath: files[1].url.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: original.path))

        await toSend.add([NSItemProvider(object: folder as NSURL)])
        XCTAssertEqual(model.problem?.title, "Not sent, folders can't be sent")
    }

    func testMoreFilesWaitForTheirTurn() async throws {
        await toSend.add([try write(10, as: "First.pdf")])
        await toSend.add([try write(10, as: "Second.pdf")])
        let first = toSend.picked[0].id
        XCTAssertEqual(toSend.picked.map { $0.files[0].name }, ["First.pdf", "Second.pdf"])
        // Closing a sheet can be told twice.
        toSend.finish(first)
        toSend.finish(first)
        XCTAssertEqual(toSend.picked.map { $0.files[0].name }, ["Second.pdf"])
        toSend.finish(toSend.picked[0].id)
    }

    func testNothingIsSentBeforeSetupIsFinished() async throws {
        FolderInbox.settings.set(false, forKey: FolderInbox.Setting.isChosen)
        await toSend.add([try write(10, as: "Lease.pdf")])
        XCTAssertEqual(model.problem?.title, "Not set up")
        XCTAssertTrue(toSend.picked.isEmpty)
        XCTAssertEqual(timesShown, 1)

        try phone.removeOther()
        try await wait(for: "the news") { if case .removed = self.model.stage { true } else { false } }
        FolderInbox.settings.set(true, forKey: FolderInbox.Setting.isChosen)
        model.problem = nil
        await toSend.add([try write(10, as: "Lease.pdf")])
        XCTAssertEqual(model.problem?.title, "Not set up")
    }

    /// The Dock takes any file, and yet Bound is never offered to open one.
    func testTheDockTakesFiles() throws {
        let types = try XCTUnwrap(Bundle.main.infoDictionary?["CFBundleDocumentTypes"] as? [[String: Any]])
        XCTAssertEqual(types.map { $0["LSHandlerRank"] as? String }, ["None"])
        XCTAssertEqual(types[0]["LSItemContentTypes"] as? [String], ["public.data", "public.directory"])
        XCTAssertTrue(NSApp.delegate!.responds(to: #selector(NSApplicationDelegate.application(_:open:))))
    }

    /// The Share menu's part has no access to keys, and passes on what it was given.
    func testTheShareMenuIsInTheApp() throws {
        let share = try XCTUnwrap(Bundle(url: XCTUnwrap(Bundle.main.builtInPlugInsURL).appending(path: "BoundShareMac.appex")))
        XCTAssertEqual(share.bundleIdentifier, "\(Bundle.main.bundleIdentifier!).share-mac")
        let about = try XCTUnwrap(share.infoDictionary?["NSExtension"] as? [String: Any])
        XCTAssertEqual(about["NSExtensionPointIdentifier"] as? String, "com.apple.share-services")
    }

    func testNotificationsWhileTheWindowIsClosed() async throws {
        defer { unsetenv("BOUND_TEST_LATER") }
        var isOpen = true, opened = 0
        var posted: [UNNotificationRequest] = []
        let notices = Notices(files: model.files, open: { opened += 1 }, isWindowOpen: { isOpen }, post: { posted.append($0) })
        model.files.refreshed = { notices.update(name: self.model.name) }
        await model.files.refresh()

        try await send(try write(10, as: "Seen.pdf"))
        try await answer("Seen.pdf", .delivered)
        XCTAssertTrue(posted.isEmpty)

        isOpen = false
        try await send(try write(10, as: "Lease.pdf"))
        try await answer("Lease.pdf", .delivered)
        try await send(try write(10, as: "Unwanted.pdf"))
        try await answer("Unwanted.pdf", .declined)
        XCTAssertEqual(posted.map(\.content.title), ["Delivered to My iPhone", "Declined on My iPhone"])
        XCTAssertEqual(posted.map(\.content.body), ["Lease.pdf", "Unwanted.pdf"])
        XCTAssertTrue(posted.allSatisfy { $0.content.sound == nil })

        // A click shows the file.
        await notices.choose(UNNotificationDefaultActionIdentifier, for: posted[0].identifier)
        XCTAssertEqual(opened, 1)
        XCTAssertEqual(model.files.toShow, sent("Lease.pdf")?.key)

        // Time runs out while the other device is away.
        phone.stop()
        try await wait(for: "the other device to go") { self.model.nearby.devices.isEmpty }
        try await send(try write(10, as: "Late.pdf"))
        XCTAssertEqual(model.reach(of: sent("Late.pdf")!), .away)
        setenv("BOUND_TEST_LATER", "4000", 1)
        await model.files.refresh()
        XCTAssertEqual(sent("Late.pdf")?.status, .expired)
        XCTAssertEqual(posted.last?.content.title, "Not delivered to My iPhone")
        XCTAssertNotNil(posted.last?.content.sound)
        try await capture("63", listed + [("expired", fileScreen("Late.pdf"), sheet)])

        FolderInbox.settings.set(false, forKey: Notices.setting)
        unsetenv("BOUND_TEST_LATER")
        try await send(try write(10, as: "Quiet.pdf"))
        setenv("BOUND_TEST_LATER", "4000", 1)
        await model.files.refresh()
        XCTAssertEqual(posted.count, 3)
    }

    func testFilesThatNeedAnAnswerComeFirst() async throws {
        _ = try phone.send(write(10, as: "Question.pdf"), mediaType: "application/pdf")
        try await wait(for: "the question") { self.model.files.waiting.count == 1 }
        try await send(try write(10, as: "Done.pdf"))
        try await answer("Done.pdf", .delivered)
        try await send(try write(10, as: "Newest.pdf"))
        XCTAssertEqual(model.files.inOrder.map(\.name), ["Question.pdf", "Newest.pdf", "Done.pdf"])
        try await capture("64", listed)

        await model.files.cancel(try XCTUnwrap(sent("Newest.pdf")))
        XCTAssertEqual(sent("Newest.pdf")?.status, .cancelled)
    }

    /// The network goes away, the Mac sleeps, and Bound quits, all during one upload.
    func testAnUploadGoesOn() async throws {
        guard let code = ProcessInfo.processInfo.environment["SENDING_RELAY_CODE"] else { throw XCTSkip("Run it with with-relay.sh.") }
        let place = try XCTUnwrap(ProcessInfo.processInfo.environment["BOUND_TEST_RELAY"])
        defer { setenv("BOUND_TEST_RELAY", place, 1) }
        let part: UInt64 = 64 << 20
        try await phone.useRelay(code)
        try await wait(for: "the news of the relay") { self.model.relay.status == .online }
        phone.stop()
        try await wait(for: "the other device to go") { self.model.nearby.devices.isEmpty }

        let block = [UInt64](0..<(1 << 17)).withUnsafeBytes { Data($0) }
        let video = folder.appending(path: "Holiday.mov")
        try (0..<258).reduce(into: Data(capacity: 260 << 20)) { video, number in video += [UInt8(number & 255)] + block }.write(to: video)
        try await send(video)
        try await wait(for: "the second part") { self.moved > part }
        XCTAssertEqual(update, .wait)

        // Whatever is asked for now gets no answer.
        setenv("BOUND_TEST_RELAY", "http://localhost:9", 1)
        try await wait(for: "the loss to be noticed") { self.model.relay.status == .offline }
        var before = moved
        XCTAssertLessThan(before, part * 4)
        await model.files.refresh()
        XCTAssertEqual(sent("Holiday.mov")?.relayCopy, .something)
        try await capture("65", listed + [("offline", fileScreen("Holiday.mov"), sheet)])
        try await wait(for: "updates not to wait for the relay") { self.update == .install }
        setenv("BOUND_TEST_RELAY", place, 1)

        NSWorkspace.shared.notificationCenter.post(name: NSWorkspace.didWakeNotification, object: nil)
        try await wait(for: "the upload to go on") { self.moved > before }
        XCTAssertGreaterThan(moved, part, "Began again")

        before = moved
        model.nearby.stop()
        model.relay.stop()
        model = AppModel(makeLink: network.makeLink)
        await model.load()
        XCTAssertEqual(sent("Holiday.mov")?.status, .waiting)
        try await wait(for: "the upload to go on") { self.moved > 0 }
        XCTAssertGreaterThanOrEqual(moved + part, before, "Repeated more than a part")
        try await wait(for: "the relay to have it", seconds: 120) { self.sent("Holiday.mov")?.isSent == true }
        XCTAssertEqual(update, .install)
        try await capture("66", listed + [("sent", fileScreen("Holiday.mov"), sheet)])

        // The other device gets it while this Mac is off, and the Mac learns of it later.
        model.relay.stop()
        phone.savesAutomatically = true
        try phone.useOnlyRelay()
        try await wait(for: "the file", seconds: 180) { self.phone.files.first?.status == .delivered }
        XCTAssertEqual(phone.content(of: "Holiday.mov"), try Data(contentsOf: video))
        try await Task.sleep(for: .seconds(2))
        await model.load()
        try await wait(for: "the receipt") { self.sent("Holiday.mov")?.status == .delivered }
    }

    // MARK: Helpers

    /// What would happen if the owner chose **Update** now.
    private var update: UpdateRules.Next {
        UpdateRules.next(isAsked: true, isAutomatic: false, UpdateRules.activity(of: model, toSend, hasWindow: true))
    }
    private var moved: UInt64 { sent("Holiday.mov").flatMap { model.files.moved[$0.id] } ?? 0 }
    private func sent(_ name: String) -> TransferInfo? { model.files.all.first { $0.isSending && $0.name == name } }

    private func send(_ file: URL) async throws {
        guard case .sent = await model.files.send(try await PickedFile.chosen(file), to: .device(receiver), for: 3600) else {
            return XCTFail(model.files.problem?.title ?? "")
        }
    }

    private func answer(_ name: String, _ status: TransferStatus) async throws {
        try await wait(for: "the offer") { self.phone.files.contains { $0.name == name && $0.status == .waiting } }
        let file = try XCTUnwrap(phone.files.first { $0.name == name })
        if status == .delivered { try phone.accept(file) } else { try phone.decline(file) }
        try await wait(for: "the answer") { self.sent(name)?.status == status }
    }
}
