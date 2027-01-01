import SwiftUI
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
        try await wait(for: "delivery") { self.phone.files.first?.status == .delivered }

        XCTAssertEqual(try contents(of: saved("Holiday")), try contents(of: original))
        XCTAssertEqual(inInbox(), ["Holiday"])
        for place in [""] + (try contents(of: original)).filter({ !$0.value.hasPrefix("link") }).keys {
            let mark = try saved("Holiday").appending(path: place).resourceValues(forKeys: [.quarantinePropertiesKey]).quarantineProperties
            XCTAssertNotNil(mark, "\(place) isn't marked as coming from elsewhere")
        }
        try await wait(for: "the list") { self.model.files.all.first?.status == .delivered }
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
        try await wait(for: "delivery") { self.phone.files.first?.status == .delivered }
        try await wait(for: "the list") { self.model.files.all.first?.status == .delivered }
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
        try await wait(for: "delivery") { self.phone.files.first?.status == .delivered }
        XCTAssertEqual(inInbox(), ["Holiday.zip"])
        try await wait(for: "the list") { self.model.files.all.first?.status == .delivered }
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
        try await wait(for: "the news") { self.phone.files.first?.status == .failed(problem: .noSpace) }
        try await wait(for: "the list") { self.model.files.all.first?.status == .failed(problem: .noSpace) }
        // Packed and unpacked, with a little more than usual besides, but for what's free.
        XCTAssertEqual(model.status(of: model.files.all[0]), "Not saved, 71.2 MB needed")
        XCTAssertEqual(inInbox(), [])

        unsetenv("BOUND_TEST_FREE")
        try phone.retry(sent)
        try await wait(for: "delivery") { self.phone.files.first?.status == .delivered }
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

        FolderInbox.noteUnpacking(file.transfer, in: FolderInbox.usual)
        try unpack()
        FolderInbox.settleLeftovers()
        XCTAssertEqual(inInbox(), [])

        try unpack()
        try deviceInbox.place(file)
        XCTAssertEqual(inInbox(), ["Holiday.zip"])

        FolderInbox.settings.removeObject(forKey: FolderInbox.Setting.saved)
        FolderInbox.noteUnpacking(file.transfer, in: FolderInbox.usual)
        try unpack()
        _ = try leavePrivate(private: hidden.path, folder: FolderInbox.usual.path, name: file.name)
        XCTAssertEqual(inInbox().count, 3)
        FolderInbox.settleLeftovers()
        try deviceInbox.place(file)
        XCTAssertEqual(inInbox(), ["Holiday (2).zip", "Holiday.zip"])

        // What was saved stays when the identity goes.
        FolderInbox.noteUnpacking(Data(2...17), in: FolderInbox.usual)
        try unpackFolder(path: file.path, name: file.name, private: unpackingPlace(of: Data(2...17), in: FolderInbox.usual).path, progress: nil)
        deviceInbox.forgetPlaces()
        XCTAssertEqual(inInbox(), ["Holiday (2).zip", "Holiday.zip"])
    }

    // MARK: - Sending

    private var identity: Identity { if case .ready(let identity) = model.stage { identity } else { fatalError() } }

    func testAFolderGoesAsItIs() async throws {
        let toSend = try await sending()
        let holiday = try writeFolder(), app = try writeFolder("Tool.app"), notes = try write(10, as: "Notes.txt")
        try FileManager.default.createSymbolicLink(atPath: holiday.appending(path: "outside").path, withDestinationPath: "/etc/hosts")
        let original = try contents(of: holiday)
        // From the picker or the Dock, and dropped on the window.
        await toSend.add([holiday])
        await toSend.add([NSItemProvider(object: app as NSURL), NSItemProvider(object: notes as NSURL)])
        XCTAssertEqual(toSend.picked.map { $0.files.map(\.name) }, [["Holiday"], ["Tool.app", "Notes.txt"]])
        let info = try XCTUnwrap(toSend.picked[0].files[0].folder?.info())
        XCTAssertEqual([info.files, info.leftOut], [4, 1])
        XCTAssertNil(toSend.picked[1].files[1].folder)
        let sam = try await addSam()
        defer { sam.other.stop() }
        let person = try XCTUnwrap(model.receivingPeople.first)
        let size = CGSize(width: 480, height: 640)
        try await capture("57-folder", [
            ("send-to", sendTo(toSend.picked[0].files), size), ("with-files", sendTo(toSend.picked[1].files), size),
            ("from-person", sendTo(toSend.picked[0].files, .person(person)), size),
        ])

        phone.savesAutomatically = true
        for file in toSend.picked.flatMap(\.files) {
            guard case .sent = await model.files.send(file, to: .device(identity.receivers[0]), for: 3600) else {
                return XCTFail(model.files.problem?.title ?? "Not sent")
            }
        }
        XCTAssertEqual(model.files.all.map(\.name).sorted(), ["Holiday", "Notes.txt", "Tool.app"])
        try await wait(for: "delivery") { self.model.files.all.allSatisfy { $0.status == .delivered } }
        XCTAssertEqual(try contents(of: phone.place(of: "Holiday")), original.filter { $0.key != "outside" })
        XCTAssertEqual(try contents(of: phone.place(of: "Tool.app")), try contents(of: app))
        XCTAssertEqual(try contents(of: holiday), original)
    }

    /// "Not sent" says why, and nothing is left of it.
    func testWhatIsWrongWithAFolder() async throws {
        let toSend = try await sending()
        let holiday = try writeFolder()
        // The owner didn't see that this one stays behind.
        let out = holiday.appending(path: "out").path
        let changed = try await refusal(holiday) { try FileManager.default.createSymbolicLink(atPath: out, withDestinationPath: "/etc") }
        XCTAssertEqual(changed, "Not sent, folder changed")
        let large = holiday.appending(path: "large").path
        let locked = try await refusal(holiday) { try FileManager.default.setAttributes([.posixPermissions: 0], ofItemAtPath: large) }
        XCTAssertEqual(locked, "Not sent, file can't be read")
        try FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: large)
        setenv("BOUND_TEST_FREE", "3000000", 1)
        let full = try await refusal(holiday) {}
        unsetenv("BOUND_TEST_FREE")
        XCTAssertTrue(full?.hasSuffix(" needed") == true, full ?? "")
        let gone = try await refusal(holiday) { try FileManager.default.removeItem(at: holiday) }
        XCTAssertEqual(gone, "Not sent, file can't be read")
        XCTAssertTrue(model.files.all.isEmpty)

        // This is said before a device is chosen.
        let deep = folder.appending(path: "Deep")
        try FileManager.default.createDirectory(at: deep.appending(path: Array(repeating: "a", count: 65).joined(separator: "/")), withIntermediateDirectories: true)
        await toSend.add([deep])
        XCTAssertEqual(model.problem?.title, "Not sent, names too long")
        await toSend.add([holiday])
        XCTAssertEqual(model.problem?.title, "Not sent, file can't be read")
        XCTAssertTrue(toSend.picked.isEmpty)
        XCTAssertEqual(PickFailure(BoundError.TooManyItems)?.problem.title, "Not sent, too many files")
    }

    /// Why a folder isn't sent if this happens once it's picked.
    /// The inbox can be Downloads, where anybody's files are.
    func testOnlyOwnFoldersAreCleanedUp() throws {
        let theirs = unpackingPlace(of: Data(1...16), in: FolderInbox.usual)
        try FileManager.default.createDirectory(at: theirs, withIntermediateDirectories: true)
        try Data("Lease.pdf".utf8).write(to: theirs.appending(path: "folder.name"))
        FolderInbox.settleLeftovers()
        XCTAssertEqual(inInbox(), [theirs.lastPathComponent])
        XCTAssertNil(FolderInbox.settings.dictionary(forKey: FolderInbox.Setting.saved))
        FolderInbox.noteUnpacking(Data(1...16), in: FolderInbox.usual)
        FolderInbox.settleLeftovers()
        XCTAssertEqual(inInbox(), [])
        XCTAssertEqual(FolderInbox.settings.dictionary(forKey: FolderInbox.Setting.unpacking)?.count, 0)
    }

    private func refusal(_ folder: URL, _ change: () throws -> Void) async throws -> String? {
        model.files.problem = nil
        let picked = try await PickedFile.chosen(folder)
        try change()
        if case .sent = await model.files.send(picked, to: .device(identity.receivers[0]), for: 3600) { XCTFail("Sent") }
        return model.files.problem?.title
    }

    private func sending() async throws -> ToSend {
        FolderInbox.settings.set(true, forKey: FolderInbox.Setting.isChosen)
        try await wait(for: "the other device") { !self.model.nearby.devices.isEmpty }
        // The Mac gets its keys in the same exchange, though not at the same moment.
        try await Task.sleep(for: .seconds(1))
        return ToSend(model: model) {}
    }

    private func sendTo(_ files: [PickedFile], _ first: Receiver? = nil) -> AnyView { AnyView(SendView(files: files, identity: identity, first: first) {}) }

    /// Everything there, also what's hidden.
    private func inInbox() -> [String] {
        (try? FileManager.default.contentsOfDirectory(atPath: FolderInbox.usual.path))?.sorted() ?? []
    }
}
