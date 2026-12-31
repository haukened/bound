import LocalAuthentication
import SwiftUI
import XCTest
@testable import Bound

/// This Mac with everything the app has, except its network, and `OtherDevice` as the owner's iPhone.
@MainActor
class TwoDevicesTestCase: XCTestCase {
    let network = MemoryNetwork()
    /// Where codes are used.
    let table = PairingTable()
    var phone: OtherDevice!
    var model: AppModel!
    var folder: URL!

    override func setUp() async throws {
        try await clear(Vault(inbox: deviceInbox))
        folder = .temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)

        phone = try OtherDevice(setUpAs: "My iPhone", makePairingLink: table.makeLink)
        let vault = Vault(inbox: deviceInbox)
        try await phone.add(
            vault.prepareToJoin(), named: "My Mac",
            // Under a test profile, the key doesn't ask for anyone.
            sign: { try await vault.signChange($0, confirmed: LAContext()) }, save: { try await vault.finish($0, saving: $1) }
        )
        model = AppModel(makeLink: network.makeLink, makePairingLink: table.makeLink)
        await model.load()
        try phone.meetOthers(makeLink: network.makeLink)
        try await wait(for: "keys to encrypt files with") { self.phone.hasPrekeys }
    }

    override func tearDown() async throws {
        model.nearby.stop()
        model.relay.stop()
        model.peopleRelays.stop()
        phone.stop()
        try FileManager.default.removeItem(at: folder)
        // The app may still read its keys. In the login keychain, that and deleting them from another
        // vault can wait for each other forever.
        try await clear(model.vault)
    }

    /// Quits the app and opens it again.
    func restart() async throws {
        await model.moved(toBackground: true)
        model = AppModel(makeLink: network.makeLink, makePairingLink: table.makeLink)
        await model.load()
    }

    func addSam() async throws -> (id: Data, other: OtherDevice) {
        let isNamed = await model.setOwnName("Ana")
        XCTAssertTrue(isNamed)
        let sam = try OtherDevice(person: "Sam", makePairingLink: table.makeLink)
        return (try await add(sam).id, sam)
    }

    /// Nobody can confirm it here, so this goes around the screens.
    @discardableResult
    func add(_ other: OtherDevice) async throws -> AddedPerson {
        let vault = model.vault
        var added: AddedPerson?
        try await other.add(
            vault.withPeople { try PairingParty.person(identity: $0, store: $1, signer: $2) },
            sign: { try await vault.signChange($0, confirmed: LAContext()) },
            save: { pairing, secrets in
                let steps = try await vault.finish(pairing, saving: secrets)
                added = pairing.addedPerson()
                return steps
            }
        )
        XCTAssertTrue(other.finished)
        await model.load()
        return try XCTUnwrap(added)
    }

    func write(_ size: Int, as name: String) throws -> URL {
        let file = folder.appending(path: name)
        try Data((0..<size).map { UInt8(truncatingIfNeeded: $0 &* 31 &+ $0 >> 8) }).write(to: file)
        return file
    }

    /// Makes a folder of a few kinds of things.
    @discardableResult
    func writeFolder(_ name: String = "Holiday") throws -> URL {
        let (files, top) = (FileManager.default, folder.appending(path: name))
        try files.createDirectory(at: top.appending(path: "Größe 🏖️"), withIntermediateDirectories: true)
        try files.createDirectory(at: top.appending(path: "empty"), withIntermediateDirectories: true)
        try Data("sand".utf8).write(to: top.appending(path: "Größe 🏖️/beach.txt"))
        try Data().write(to: top.appending(path: ".hidden"))
        try Data(count: 3_000_000).write(to: top.appending(path: "large"))
        try Data("#!/bin/sh".utf8).write(to: top.appending(path: "tool"))
        try files.setAttributes([.posixPermissions: 0o755], ofItemAtPath: top.appending(path: "tool").path)
        try files.createSymbolicLink(atPath: top.appending(path: "latest").path, withDestinationPath: "Größe 🏖️")
        return top
    }

    /// Everything in a folder by its path, without following links.
    func contents(of top: URL) throws -> [String: String] {
        let files = FileManager.default
        var all: [String: String] = [:]
        for path in try files.subpathsOfDirectory(atPath: top.path) {
            let place = top.appending(path: path).path
            let about = try files.attributesOfItem(atPath: place)
            all[path] = switch about[.type] as? FileAttributeType {
            case .typeDirectory?: "folder"
            case .typeSymbolicLink?: "link to \(try files.destinationOfSymbolicLink(atPath: place))"
            default: "\((about[.posixPermissions] as? Int ?? 0) & 0o100 != 0 ? "program" : "file") \(try Data(contentsOf: URL(filePath: place)).hashValue)"
            }
        }
        return all
    }

    func saved(_ name: String) -> URL { FolderInbox.usual.appending(path: name) }
    func exists(_ name: String) -> Bool { FileManager.default.fileExists(atPath: saved(name).path) }

    private func clear(_ vault: Vault) async throws {
        try await vault.leave()
        FolderInbox.settings.removePersistentDomain(forName: "us.hauken.bound.\(profile!)")
        try? FileManager.default.removeItem(at: FolderInbox.usual)
        let folders = try FileManager.default.contentsOfDirectory(at: .applicationSupportDirectory, includingPropertiesForKeys: nil)
        for folder in folders where folder.lastPathComponent.hasPrefix("Bound-\(profile!)") { try await remove(folder) }
    }

    /// What was going on ends soon after the app lets go of it. If a file is made meanwhile, macOS says
    /// that the folder can't be removed.
    private func remove(_ folder: URL) async throws {
        for _ in 0..<50 {
            if (try? FileManager.default.removeItem(at: folder)) != nil { return }
            try await Task.sleep(for: .milliseconds(100))
        }
        try FileManager.default.removeItem(at: folder)
    }

    @nonobjc func wait(for what: String, seconds: Int = 30, line: UInt = #line, _ isDone: () -> Bool) async throws {
        for _ in 0..<seconds * 20 {
            if isDone() { return }
            try await Task.sleep(for: .milliseconds(50))
        }
        XCTFail("Waited too long for \(what)", line: line)
        // With `continueAfterFailure` off, XCTest would wait forever for an asynchronous teardown.
        throw CancellationError()
    }

    /// Saves pictures of every screen in both appearances, if asked to.
    func capture(_ name: String, _ more: [(String, AnyView, CGSize)] = []) async throws {
        guard ProcessInfo.processInfo.environment["SCREENSHOTS"] != nil else { return }
        let size = CGSize(width: 640, height: 560)
        var screens = more
        if screens.isEmpty, case .ready(let identity) = model.stage {
            screens = [
                ("files", AnyView(NavigationStack { FilesView(identity: identity) }), size),
                ("inbox", AnyView(InboxSetupView()), size),
                ("settings", AnyView(NavigationStack { SettingsView() }), size),
                ("menu", AnyView(MenuView(model: model)), CGSize(width: 360, height: 300)),
            ]
        }
        let out = URL.temporaryDirectory.appending(path: "Screenshots")
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        for (screen, view, size) in screens {
            for dark in [false, true] {
                let window = NSWindow(contentRect: CGRect(origin: .zero, size: size), styleMask: [.titled, .closable, .fullSizeContentView], backing: .buffered, defer: false)
                window.isReleasedWhenClosed = false
                window.titlebarAppearsTransparent = true
                window.titleVisibility = .hidden
                window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
                window.contentView = NSHostingView(rootView: view.environment(model).environment(ToSend(model: model) {}).environment(Updates { .init() }).tint(.boundLink).background(Color.boundBackground))
                window.orderFront(nil)
                try await Task.sleep(for: .milliseconds(700))
                let frame = window.contentView!.superview!
                let picture = frame.bitmapImageRepForCachingDisplay(in: frame.bounds)!
                frame.cacheDisplay(in: frame.bounds, to: picture)
                // The window's own picture leaves out what scrolls.
                for scroll in scrolling(in: frame) {
                    guard let content = scroll.documentView, let part = content.bitmapImageRepForCachingDisplay(in: content.bounds) else { continue }
                    content.cacheDisplay(in: content.bounds, to: part)
                    NSGraphicsContext.saveGraphicsState()
                    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: picture)
                    NSBezierPath(rect: scroll.convert(scroll.bounds, to: nil)).addClip()
                    part.draw(in: content.convert(content.bounds, to: nil), from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: false, hints: nil)
                    NSGraphicsContext.restoreGraphicsState()
                }
                try picture.representation(using: .png, properties: [:])!.write(to: out.appending(path: "\(name)-\(screen)-\(dark ? "dark" : "light").png"))
                window.close()
            }
        }
        print("Screenshots in \(out.path)")
    }

    private func scrolling(in view: NSView) -> [NSScrollView] {
        if let scroll = view as? NSScrollView { return [scroll] }
        return view.subviews.flatMap(scrolling)
    }
}
