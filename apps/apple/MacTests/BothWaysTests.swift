import XCTest
@testable import Bound

/// Two people add each other over Bluetooth, where either device may find the other, and strangers find the one that
/// entered the code. The air is an object, as in `PiecesTests`, and everything above it is the app's.
@MainActor
final class BothWaysTests: XCTestCase {
    private let sky = Sky()
    private var ana: OtherDevice!
    private var sam: OtherDevice!

    override func setUp() async throws {
        ana = try OtherDevice(person: "Ana", makePairingLink: sky.makeLink)
        sam = try OtherDevice(person: "Sam", makePairingLink: sky.makeLink)
    }

    override func tearDown() async throws {
        ana.stop()
        sam.stop()
    }

    /// A PC is always the one that connects. Two Apple devices may both, at the same time.
    func testWhicheverConnects() async throws {
        for isTyped in [false, true] {
            for finds in [Sky.Finds.entering, .showing, .both] {
                sky.finds = finds
                try start(isTyped: isTyped)
                try await finish("\(isTyped), \(finds)")
            }
        }
    }

    /// Strangers come first. They take all the room there is for those who connect, and say nothing, write junk, or say a
    /// little at a time.
    func testStrangersAtTheEnteringDevice() async throws {
        for isTyped in [false, true] {
            for finds in [Sky.Finds.entering, .showing, .both] {
                sky.finds = finds
                let strangers = (0..<6).map { _ in UUID() }
                sky.entered = { entering in
                    let door = entering.air.door!
                    // More than there's room for.
                    for stranger in strangers { _ = door.wrote(Data([0, 1, 0]), offset: 0, by: stranger) }
                    _ = door.wrote(Data([1, 1, 0]) + Data(repeating: 99, count: 300), offset: 0, by: strangers[0])
                    _ = door.wrote(Data([1, 1, 0, 21]), offset: 0, by: strangers[1])
                }
                try start(isTyped: isTyped)
                try await finish("\(isTyped), \(finds)")
            }
        }
    }

    /// The app lets others find it from when it has the code until it's connected, and again if that breaks.
    func testCanBeFoundUntilConnected() async throws {
        for isTyped in [false, true] {
            sky.finds = .showing
            sky.breaks = 1
            sam.answer = .wait
            let code = try isTyped ? sam.showDigitsToPerson() : sam.showCodeToPerson()
            let model = PairingModel(.person, vault: Vault(inbox: deviceInbox), makeLink: sky.makeLink, makeParty: { [ana] in try ana!.person() }, finished: { _ in })
            model.start(isTyped ? .type : .scan)
            if isTyped { model.typed(code) } else { try await wait(for: "the camera") { model.scanned(code) && model.stage != .code } }
            try await wait(for: "the question") { model.stage == .askToAddPerson(name: "Sam", isKnown: false) }
            let link = try XCTUnwrap(sky.entering)
            try await wait(for: "the second connection") { link.wasFound.count == 4 }
            XCTAssertEqual(link.wasFound, [true, false, true, false])
            model.cancel()
            XCTAssertEqual(link.wasFound.last, false)
        }
    }

    private func start(isTyped: Bool) throws {
        if isTyped { try sam.type(ana.showDigitsToPerson()) } else { try sam.scan(ana.showCodeToPerson()) }
    }

    private func finish(_ how: String) async throws {
        try await wait(for: "both, \(how)") { self.ana.finished && self.sam.finished }
        XCTAssertNil(ana.ending)
        XCTAssertNil(sam.ending)
    }

    private func wait(for what: String, _ isDone: () -> Bool) async throws {
        for _ in 0..<600 where !isDone() { try await Task.sleep(for: .milliseconds(50)) }
        // A failed assertion would stop the test in the middle of this, and its teardown would wait forever.
        if !isDone() { throw Late(what: what) }
    }
}

struct Late: Error { let what: String }

/// Everybody who adds somebody over Bluetooth now.
@MainActor
private final class Sky {
    enum Finds { case entering, showing, both }

    var finds = Finds.both
    /// How many connections break once the other device has proved itself.
    var breaks = 0
    /// Happens before anybody finds a device that has entered a code.
    var entered: (SkyLink) -> Void = { _ in }
    fileprivate(set) var entering: SkyLink?
    fileprivate var showing: SkyLink?

    func makeLink(handle: @escaping (PairingLink.Event) -> Void) -> any PairingCarrier { SkyLink(self, handle) }
}

@MainActor
private final class SkyLink: PairingCarrier {
    private let sky: Sky
    private let handle: (PairingLink.Event) -> Void
    private var streams: StreamConnections!
    /// Where others connect to this device.
    private(set) var air: Air!
    /// Who's at the other end of the connections that this device opened.
    private var others: [UInt64: SkyLink] = [:]
    /// Whether others could find it, each time that changed.
    private(set) var wasFound: [Bool] = []
    private var isStopped = false
    let isCutOff = false

    init(_ sky: Sky, _ handle: @escaping (PairingLink.Event) -> Void) {
        (self.sky, self.handle) = (sky, handle)
        streams = StreamConnections { [weak self] event in
            guard let self else { return }
            if case .closed(let number) = event { self.tryAgain(number) }
            self.handle(.connection(event))
        }
        air = Air { [weak self] in self?.streams.start($0) ?? false }
    }

    func lookAround() async -> Surroundings { Surroundings() }

    func listen(as name: String, bluetooth service: Data?) {
        sky.showing = self
        handle(.listening(port: nil))
    }

    func find(at addresses: [PairingAddress], bluetooth service: Data?, isOther: @escaping @MainActor (String) -> Bool) {
        guard let showing = sky.showing else { return XCTFail("Nobody shows a code") }
        sky.entering = self
        wasFound = [true]
        sky.entered(self)
        if sky.finds != .showing { connect(to: showing) }
        if sky.finds != .entering { showing.connect(to: self) }
    }

    func isConnected(_ isConnected: Bool) {
        guard sky.entering === self, !isStopped, wasFound.last == isConnected else { return }
        wasFound.append(!isConnected)
        guard isConnected, sky.breaks > 0 else { return }
        sky.breaks -= 1
        Task {
            try? await Task.sleep(for: .milliseconds(500))
            self.sky.showing?.loseAll()
        }
    }

    func send(_ bytes: Data, on number: UInt64) { streams.send(bytes, on: number) }

    func close(_ number: UInt64) {
        streams.close(number)
        tryAgain(number)
    }

    func stop() {
        isStopped = true
        streams.closeAll()
        if sky.entering === self, wasFound.last == true { wasFound.append(false) }
    }

    /// The connections that it opened are gone.
    func loseAll() { for number in others.keys { streams.lost(number) } }

    private func connect(to other: SkyLink) {
        guard !isStopped, !other.isStopped else { return }
        let number = streams.newNumber()
        others[number] = other
        streams.start(other.air.pipe(of: UUID(), stream: .random(in: 0...255)), as: number)
    }

    private func tryAgain(_ number: UInt64) {
        guard let other = others.removeValue(forKey: number) else { return }
        Task {
            try? await Task.sleep(for: .milliseconds(300))
            self.connect(to: other)
        }
    }
}
