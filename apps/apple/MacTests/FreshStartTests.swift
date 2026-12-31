import LocalAuthentication
import SwiftUI
import XCTest
@testable import Bound

/// What was set up before 0.5.0, with keys that Bound no longer uses.
final class FreshStartTests: TwoDevicesTestCase {
    private var keychain: Keychain { Keychain(service: "us.hauken.bound-\(profile!)".lowercased()) }
    private var data: URL { .applicationSupportDirectory.appending(path: "Bound-\(profile!)") }

    /// Leaves this Mac as an older Bound would.
    private func goBack() async throws {
        await model.moved(toBackground: true)
        try await clear(model.vault)
        for name in ["device-keys", "owner-secret-00000001", "prekeys-ab-1-once-x"] { try keychain.save(Data("old".utf8), as: name) }
        try FileManager.default.createDirectory(at: data, withIntermediateDirectories: true)
        try Data("old".utf8).write(to: data.appending(path: "bound.sqlite"))
        model = AppModel(makeLink: network.makeLink, makePairingLink: table.makeLink)
    }

    func testAsksToSetUpAgain() async throws {
        let saved = try write(1000, as: "Saved.txt")
        try await goBack()

        await model.load()
        guard case .new = model.stage else { return XCTFail("\(model.stage)") }
        XCTAssertTrue(FreshStart.isNeeded)
        XCTAssertEqual(try keychain.names(), [])
        XCTAssertFalse(FileManager.default.fileExists(atPath: data.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: saved.path))

        try await capture("welcome", [("again", AnyView(SetupView()), CGSize(width: 640, height: 560))])

        // It still says so if Bound is quit first.
        try await restart()
        guard case .new = model.stage else { return XCTFail("\(model.stage)") }
        XCTAssertTrue(FreshStart.isNeeded)

        _ = try await model.vault.create(named: "My Mac", confirmed: LAContext())
        await model.load()
        guard case .ready = model.stage else { return XCTFail("\(model.stage)") }
        XCTAssertFalse(FreshStart.isNeeded)
    }

    /// An older copy of Bound was opened after the update.
    func testOldKeysDoNotEndANewIdentity() async throws {
        guard case .ready(let before) = model.stage else { return XCTFail("\(model.stage)") }
        try keychain.save(Data("old".utf8), as: "device-keys")
        try await restart()
        guard case .ready(let now) = model.stage else { return XCTFail("\(model.stage)") }
        XCTAssertEqual(now.devices().map(\.id), before.devices().map(\.id))
        XCTAssertFalse(FreshStart.isNeeded)
        XCTAssertFalse(try keychain.has("device-keys"))
    }

    func testANewMacIsNotToldToSetUpAgain() async throws {
        try await clear(model.vault)
        try await restart()
        guard case .new = model.stage else { return XCTFail("\(model.stage)") }
        XCTAssertFalse(FreshStart.isNeeded)
    }
}
