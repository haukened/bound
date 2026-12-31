import SwiftUI
import UserNotifications
import XCTest
@testable import Bound

/// Files for any of the owner's devices: this Mac, an iPhone and a tablet. All save by themselves what's for
/// them alone.
final class AnyDeviceTests: TwoDevicesTestCase {
    private var tablet: OtherDevice!
    private var identity: Identity {
        guard case .ready(let identity) = model.stage else { preconditionFailure() }
        return identity
    }

    override func tearDown() async throws {
        tablet?.stop()
        try await super.tearDown()
    }

    func testSendAFileAndAFolderNearby() async throws {
        XCTAssertFalse(identity.canSendToAny(), "With only one other device there's nothing to choose")
        try await addTablet()
        let photo = try await PickedFile.chosen(write(300_000, as: "Lease.pdf"))
        try await capture("150-any", [("send-to", AnyView(SendView(files: [photo], identity: identity) {}), CGSize(width: 480, height: 560))])
        try await send(photo)
        XCTAssertEqual(model.name(of: sent("Lease.pdf")), "Any of my devices")
        try await wait(for: "both to ask") { self.onPhone("Lease.pdf")?.status == .waiting && self.onTablet("Lease.pdf")?.status == .waiting }
        XCTAssertEqual(model.status(of: sent("Lease.pdf")), "Sending")

        try phone.accept(onPhone("Lease.pdf")!)
        try await wait(for: "delivery") { self.sent("Lease.pdf").status == .delivered }
        XCTAssertEqual(phone.content(of: "Lease.pdf")?.count, 300_000)
        XCTAssertEqual(model.name(of: sent("Lease.pdf")), "My iPhone")
        try await wait(for: "the tablet to hear") { self.onTablet("Lease.pdf")?.elsewhere?.state == .saved }
        XCTAssertEqual(onTablet("Lease.pdf")?.status, .cancelled)
        XCTAssertNil(tablet.content(of: "Lease.pdf"))
        try await take("151-saved", AnyView(NavigationStack { FileView(id: sent("Lease.pdf").key, identity: identity) }))

        let holiday = try writeFolder()
        try await send(.chosen(holiday))
        try await wait(for: "both to ask") { self.onPhone("Holiday")?.status == .waiting && self.onTablet("Holiday")?.isFolder == true }
        try tablet.accept(onTablet("Holiday")!)
        try await wait(for: "delivery") { self.sent("Holiday").status == .delivered }
        XCTAssertEqual(try contents(of: tablet.place(of: "Holiday")), try contents(of: holiday))
        XCTAssertNil(phone.content(of: "Holiday"))

        try await send(.chosen(write(10, as: "No.txt")))
        try await wait(for: "both to ask") { self.onPhone("No.txt")?.status == .waiting && self.onTablet("No.txt")?.status == .waiting }
        try phone.decline(onPhone("No.txt")!)
        try await wait(for: "the end of it everywhere") { self.sent("No.txt").status == .declined && self.onTablet("No.txt")?.status == .cancelled }
        XCTAssertEqual(model.status(of: sent("No.txt")), "Not delivered, declined")
    }

    func testNobodyIsNear() async throws {
        try await addTablet()
        for device in [phone!, tablet!] { device.goAway() }
        try await wait(for: "them to leave") { self.model.nearby.devices.isEmpty }
        try await send(.chosen(write(1000, as: "Late.pdf")))
        XCTAssertEqual(model.status(of: sent("Late.pdf")), "Not sent, no device nearby")
        try await take("152-nobody-near", AnyView(NavigationStack { FileView(id: sent("Late.pdf").key, identity: identity) }))
        // It goes to whichever comes first.
        try tablet.meetOthers(makeLink: network.makeLink)
        try await wait(for: "the tablet to ask") { self.onTablet("Late.pdf")?.status == .waiting }
        try tablet.accept(onTablet("Late.pdf")!)
        try await wait(for: "delivery") { self.sent("Late.pdf").status == .delivered }
    }

    /// It asks here too, and no notification says that it was saved by itself.
    func testAskedOnTheMac() async throws {
        try await addTablet()
        var posted: [UNNotificationRequest] = []
        let notices = Notices(files: model.files, open: {}, isWindowOpen: { false }, post: { posted.append($0) })
        model.files.refreshed = { notices.update(name: self.model.nameInNotice) }
        await model.files.refresh()
        for name in ["One.pdf", "Two.pdf"] { _ = try phone.sendToAny(write(500_000, as: name), mediaType: "application/pdf") }
        try await wait(for: "both to ask") { self.model.files.waiting.count == 2 && self.tablet.files.count { $0.status == .waiting } == 2 }
        XCTAssertFalse(exists("One.pdf"))
        await model.files.accept(received("One.pdf"))
        try await wait(for: "the file") { self.exists("One.pdf") && self.received("One.pdf").status == .delivered }
        try tablet.accept(onTablet("Two.pdf")!)
        try await wait(for: "the Mac to hear") { self.model.status(of: self.received("Two.pdf")) == "Saved on Tablet" }
        XCTAssertFalse(exists("Two.pdf"))
        XCTAssertTrue(model.files.waiting.isEmpty)
        XCTAssertEqual(Set(posted.map(\.content.title)), ["From My iPhone"])
    }

    /// It says why nothing goes there, and goes on once the relay was updated.
    func testAnOlderRelay() async throws {
        guard let code = ProcessInfo.processInfo.environment["OLDER_RELAY_CODE"] else { throw XCTSkip("Run it with with-relay.sh.") }
        let place = try XCTUnwrap(ProcessInfo.processInfo.environment["BOUND_TEST_RELAY"]), relay = try SlowRelay(to: place)
        relay.turn(older: true)
        setenv("BOUND_TEST_RELAY", relay.address, 1)
        defer {
            setenv("BOUND_TEST_RELAY", place, 1)
            relay.stop()
        }
        try await addTablet()
        try await phone.useRelay(code)
        try await wait(for: "the news of the relay") { self.model.relay.status == .online }
        try await wait(for: "the tablet to hear") { self.tablet.relayAddress != nil }
        for device in [phone!, tablet!] { try device.useOnlyRelay() }
        try await wait(for: "them to leave") { self.model.nearby.devices.isEmpty && self.tablet.isOnline }
        XCTAssertEqual(model.relay.takesFilesForAny, false)
        try await send(.chosen(write(1000, as: "Later.pdf")))
        try await wait(for: "the reason") { self.model.status(of: self.sent("Later.pdf")) == "Not sent, update your relay" }
        XCTAssertEqual(sent("Later.pdf").relayCopy, .nothing)

        relay.turn(off: true)
        relay.turn(older: false)
        relay.turn(off: false)
        try await wait(for: "all of it to be there") { self.sent("Later.pdf").isSent }
        XCTAssertEqual(model.status(of: sent("Later.pdf")), "Sent")
        try await wait(for: "the tablet to ask") { self.onTablet("Later.pdf")?.status == .waiting }
    }

    /// A device that's added after sending has no key for the file.
    func testAnotherDeviceComesLater() async throws {
        try await addTablet()
        for device in [phone!, tablet!] { device.goAway() }
        try await wait(for: "them to leave") { self.model.nearby.devices.isEmpty }
        try await send(.chosen(write(1000, as: "Late.pdf")))
        XCTAssertEqual(Set(sent("Late.pdf").openers), Set(identity.receivers.map(\.id)))
        let new = try OtherDevice()
        defer { new.stop() }
        try await phone.addDevice(new, named: "New")
        try new.meetOthers(makeLink: network.makeLink)
        try await wait(for: "the new one") { self.model.nearby.devices.count == 1 && self.identity.devices().count == 4 }
        XCTAssertEqual(model.status(of: sent("Late.pdf")), "Not sent, no device nearby")
        try tablet.meetOthers(makeLink: network.makeLink)
        try await wait(for: "the tablet to ask") { self.onTablet("Late.pdf")?.status == .waiting }
        XCTAssertEqual(model.status(of: sent("Late.pdf")), "Sending")
        XCTAssertTrue(new.files.isEmpty)
    }

    func testThroughTheRelay() async throws {
        guard let code = ProcessInfo.processInfo.environment["ANY_RELAY_CODE"] else { throw XCTSkip("Run it with with-relay.sh.") }
        try await addTablet()
        try await phone.useRelay(code)
        try await wait(for: "the news of the relay") { self.model.relay.status == .online }
        try await wait(for: "the tablet to hear") { self.tablet.relayAddress != nil }
        for device in [phone!, tablet!] { try device.useOnlyRelay() }
        try await wait(for: "them to leave") { self.model.nearby.devices.isEmpty && self.phone.isOnline && self.tablet.isOnline }
        XCTAssertEqual(model.relay.takesFilesForAny, true)
        var posted: [String] = []
        let notices = Notices(files: model.files, open: {}, isWindowOpen: { false }, post: { posted.append($0.content.title) })
        model.files.refreshed = { notices.update(name: self.model.nameInNotice) }
        await model.files.refresh()

        try await send(.chosen(write(500_000, as: "One.pdf")))
        try await wait(for: "both to ask") { self.onPhone("One.pdf")?.status == .waiting && self.onTablet("One.pdf")?.status == .waiting }
        try await wait(for: "all of it to be there") { self.sent("One.pdf").isSent }
        XCTAssertEqual(model.status(of: sent("One.pdf")), "Sent")
        XCTAssertNil(tablet.content(of: "One.pdf"))
        try tablet.accept(onTablet("One.pdf")!)
        try await wait(for: "delivery") { self.sent("One.pdf").status == .delivered }
        XCTAssertEqual(model.name(of: sent("One.pdf")), "Tablet")
        XCTAssertEqual(posted, ["Sent to any of your devices", "Delivered to Tablet"])
        try await wait(for: "the phone to hear") { self.onPhone("One.pdf")?.elsewhere?.state == .saved }

        _ = try phone.sendToAny(write(500_000, as: "Two.pdf"), mediaType: "application/pdf")
        try await wait(for: "the Mac to ask") { self.model.files.waiting.count == 1 }
        await model.files.accept(received("Two.pdf"))
        try await wait(for: "the file") { self.exists("Two.pdf") }
        try await wait(for: "the tablet to hear") { self.onTablet("Two.pdf")?.elsewhere?.state == .saved }
    }

    // MARK: - What the tests have in common

    /// All three have met, so each has keys to encrypt files with for the others.
    private func addTablet() async throws {
        FolderInbox.settings.set(true, forKey: FolderInbox.Setting.isChosen)
        FolderInbox.settings.set(true, forKey: FolderInbox.Setting.savesAutomatically)
        tablet = try OtherDevice()
        try await phone.addDevice(tablet, named: "Tablet")
        for device in [phone!, tablet!] { device.savesAutomatically = true }
        phone.goAway()
        try phone.meetOthers(makeLink: network.makeLink)
        try await wait(for: "the Mac to hear of the tablet") { self.identity.devices().count == 3 }
        try tablet.meetOthers(makeLink: network.makeLink)
        try await wait(for: "all to be near") { self.model.nearby.devices.count == 2 }
        XCTAssertTrue(identity.canSendToAny())
        // Keys come after the first hello.
        try await Task.sleep(for: .seconds(2))
    }

    private func send(_ file: PickedFile) async throws {
        guard case .sent(let sent) = await model.files.send(file, to: .any, for: 3600) else {
            return XCTFail(model.files.problem?.title ?? "Not sent")
        }
        XCTAssertTrue(sent.isForAny)
    }

    private func onPhone(_ name: String) -> TransferInfo? { phone.files.first { $0.name == name } }
    private func onTablet(_ name: String) -> TransferInfo? { tablet.files.first { $0.name == name } }
    private func sent(_ name: String) -> TransferInfo { model.files.all.first { $0.isSending && $0.name == name }! }
    private func received(_ name: String) -> TransferInfo { model.files.all.first { !$0.isSending && $0.name == name }! }
    private func take(_ name: String, _ view: AnyView) async throws { try await capture(name, [("any", view, CGSize(width: 640, height: 560))]) }
}
