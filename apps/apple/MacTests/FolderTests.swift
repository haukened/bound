import XCTest
@testable import Bound

/// Folders between this Mac and `OtherDevice`.
final class FolderTests: TwoDevicesTestCase {
    /// "Holiday" with the files "A" and "a".
    private let twoCases = Data(base64Encoded: """
        UEsDBBQAAAgAAAAAIQAAAAAAAAAAAAAAAAAIAAAASG9saWRheS9QSwMEFAAICAAAAAAhAAAAAAADAAAAAwAAAAkAAABIb2xpZGF5L0FvbmVQSwcI8YZsegMAAAADAAAAUEsD\
        BBQACAgAAAAAIQAAAAAAAwAAAAMAAAAJAAAASG9saWRheS9hdHdvUEsHCGaKyhEDAAAAAwAAAFBLAQItAxQAAAgAAAAAIQAAAAAAAAAAAAAAAAAIAAAAAAAAAAAAEADtQQAA\
        AABIb2xpZGF5L1BLAQItAxQACAgAAAAAIQDxhmx6AwAAAAMAAAAJAAAAAAAAAAAAAACkgSYAAABIb2xpZGF5L0FQSwECLQMUAAgIAAAAACEAZorKEQMAAAADAAAACQAAAAAA\
        AAAAAAAApIFgAAAASG9saWRheS9hUEsFBgAAAAADAAMApAAAAJoAAAAAAA==
        """)!
    private let packedType = "application/vnd.bound.folder+zip"

    func testAFolderArrivesAsItWas() async throws {
        let original = try writeFolder()
        _ = try phone.send(folder: original)
        try await wait(for: "the question") { self.model.files.waiting.count == 1 }
        let waiting = model.files.waiting[0]
        XCTAssertEqual([waiting.name, waiting.kind], ["Holiday", "Folder"])
        XCTAssertTrue(waiting.shownDetails.hasPrefix("Holiday, folder, 3"), waiting.shownDetails)
        XCTAssertEqual(inInbox(), [])
        try await capture("55-folder-waiting")
        await model.files.accept(waiting)
        try await wait(for: "delivery") { self.phone.files[0].status == .delivered }

        XCTAssertEqual(try contents(of: saved("Holiday")), try contents(of: original))
        XCTAssertEqual(inInbox(), ["Holiday"])
        for place in [""] + (try contents(of: original)).filter({ !$0.value.hasPrefix("link") }).keys {
            let mark = try saved("Holiday").appending(path: place).resourceValues(forKeys: [.quarantinePropertiesKey]).quarantineProperties
            XCTAssertNotNil(mark, "\(place) isn't marked as coming from elsewhere")
        }
        try await wait(for: "the list") { self.model.files.all[0].status == .delivered }
        XCTAssertEqual(FolderInbox.place(of: model.files.all[0])?.lastPathComponent, "Holiday")
        XCTAssertFalse(deviceInbox.isSavedAsZip(model.files.all[0]))

        // Nothing is merged.
        FolderInbox.settings.set(true, forKey: FolderInbox.Setting.savesAutomatically)
        try FileManager.default.removeItem(at: original.appending(path: "tool"))
        _ = try phone.send(folder: original)
        try await wait(for: "delivery without a question") { self.phone.files.count { $0.status == .delivered } == 2 }
        XCTAssertEqual(try contents(of: saved("Holiday (2)")), try contents(of: original))
        XCTAssertTrue(exists("Holiday/tool"))
    }

    func testWhatThisMacCannotHoldIsAZip() async throws {
        FolderInbox.settings.set(true, forKey: FolderInbox.Setting.savesAutomatically)
        let zip = folder.appending(path: "Holiday.zip")
        try twoCases.write(to: zip)
        _ = try phone.send(zip, mediaType: packedType)
        try await wait(for: "delivery") { self.phone.files[0].status == .delivered }
        try await wait(for: "the list") { self.model.files.all[0].status == .delivered }
        XCTAssertEqual(inInbox(), ["Holiday.zip"])
        XCTAssertEqual(try Data(contentsOf: saved("Holiday.zip")), twoCases)
        XCTAssertNotNil(try saved("Holiday.zip").resourceValues(forKeys: [.quarantinePropertiesKey]).quarantineProperties)
        XCTAssertTrue(deviceInbox.isSavedAsZip(model.files.all[0]))
        XCTAssertEqual(FolderInbox.place(of: model.files.all[0])?.lastPathComponent, "Holiday.zip")
        try await capture("56-saved-as-zip")
    }

    func testAnOrdinaryZipStaysOneAndABadFolderFails() async throws {
        FolderInbox.settings.set(true, forKey: FolderInbox.Setting.savesAutomatically)
        let zip = folder.appending(path: "Holiday.zip")
        try twoCases.write(to: zip)
        _ = try phone.send(zip, mediaType: "application/zip")
        try await wait(for: "delivery") { self.phone.files[0].status == .delivered }
        XCTAssertEqual(inInbox(), ["Holiday.zip"])
        try await wait(for: "the list") { self.model.files.all[0].status == .delivered }
        XCTAssertFalse(deviceInbox.isSavedAsZip(model.files.all[0]))

        try (twoCases + Data([0])).write(to: zip)
        let bad = try phone.send(zip, mediaType: packedType)
        try await wait(for: "the refusal") { self.phone.files.first { $0.id == bad.id }?.status == .failed(problem: .damaged) }
        XCTAssertEqual(inInbox(), ["Holiday.zip"])
    }

    func testTooLittleSpaceIsSaidBeforeItIsUnpacked() async throws {
        defer { unsetenv("BOUND_TEST_FREE") }
        FolderInbox.settings.set(true, forKey: FolderInbox.Setting.savesAutomatically)
        setenv("BOUND_TEST_FREE", "3000000", 1)
        let sent = try phone.send(folder: writeFolder())
        try await wait(for: "the news") { self.phone.files[0].status == .failed(problem: .noSpace) }
        try await wait(for: "the list") { self.model.files.all[0].status == .failed(problem: .noSpace) }
        // Packed and unpacked, with a little more than usual besides, but for what's free.
        XCTAssertEqual(model.status(of: model.files.all[0]), "Not saved, 71.2 MB needed")
        XCTAssertEqual(inInbox(), [])

        unsetenv("BOUND_TEST_FREE")
        try phone.retry(sent)
        try await wait(for: "delivery") { self.phone.files[0].status == .delivered }
        XCTAssertEqual(inInbox(), ["Holiday"])
    }

    /// Bound is stopped before, in the middle of and after the move.
    func testAFolderIsSavedOnlyOnce() throws {
        let packed = folder.appending(path: "packed")
        try twoCases.write(to: packed)
        let file = ArrivedFile(transfer: Data(1...16), path: packed.path, name: "Holiday", isFolder: true)
        let hidden = unpackingPlace(of: file.transfer, in: FolderInbox.usual)
        let unpack = { try unpackFolder(path: file.path, name: file.name, private: hidden.path, progress: nil) }
        try FileManager.default.createDirectory(at: FolderInbox.usual, withIntermediateDirectories: true)

        try unpack()
        FolderInbox.settleLeftovers()
        XCTAssertEqual(inInbox(), [])

        try unpack()
        try deviceInbox.place(file)
        XCTAssertEqual(inInbox(), ["Holiday.zip"])

        FolderInbox.settings.removeObject(forKey: FolderInbox.Setting.saved)
        try unpack()
        _ = try leavePrivate(private: hidden.path, folder: FolderInbox.usual.path, name: file.name)
        XCTAssertEqual(inInbox().count, 3)
        FolderInbox.settleLeftovers()
        try deviceInbox.place(file)
        XCTAssertEqual(inInbox(), ["Holiday (2).zip", "Holiday.zip"])

        // What was saved stays when the identity goes.
        try unpackFolder(path: file.path, name: file.name, private: unpackingPlace(of: Data(2...17), in: FolderInbox.usual).path, progress: nil)
        deviceInbox.forgetPlaces()
        XCTAssertEqual(inInbox(), ["Holiday (2).zip", "Holiday.zip"])
    }

    /// Everything there, also what's hidden.
    private func inInbox() -> [String] {
        (try? FileManager.default.contentsOfDirectory(atPath: FolderInbox.usual.path))?.sorted() ?? []
    }
}
