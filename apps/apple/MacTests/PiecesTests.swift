import XCTest
@testable import Bound

/// How a stream travels in pieces to and from a device without Bluetooth channels. The air here is an
/// object, so this needs no Bluetooth, and says nothing about the radio.
@MainActor
final class PiecesTests: XCTestCase {
    private let first = StreamConnections.firstNumber
    /// The device that shows a code, and what it heard on each connection.
    private var shower = Heard()
    private lazy var showing = StreamConnections { [weak self] in self?.shower.note($0) }
    private lazy var air = Air { [weak self] in self?.showing.start($0) ?? false }

    override func setUp() async throws { continueAfterFailure = false }

    func testOnlyTakesPieces() {
        XCTAssertEqual(Piece.begin.value(in: 7), Data([0, 7]))
        XCTAssertEqual(Piece.bytes(Data([5, 6])).value(in: 255), Data([1, 255, 5, 6]))
        XCTAssertEqual(Piece.end.value(in: 0), Data([2, 0]))
        for piece in [Piece.begin, .bytes(Data([0])), .bytes(Data(count: 510)), .end] {
            // Part of other data, whose first index isn't 0.
            let read = Piece.read((Data([9]) + piece.value(in: 3)).dropFirst())
            XCTAssertEqual(read?.piece, piece)
            XCTAssertEqual(read?.stream, 3)
        }
        for wrong: [UInt8] in [[], [0], [1], [0, 7, 1], [1, 7], [2, 7, 0], [3, 7], [255, 7, 1], [1, 7] + Array(repeating: 1, count: 511)] {
            XCTAssertNil(Piece.read(Data(wrong)), "\(wrong)")
        }
    }

    /// Everything arrives, in order, however short the values are and however few the radio takes.
    func testCarriesBytesBothWaysThenCloses() async {
        for size in [20, 182, 2000] {
            shower = Heard()
            air.size = size
            let heard = Heard()
            let other = StreamConnections { heard.note($0) }
            let number = other.newNumber()
            XCTAssertTrue(other.start(air.pipe(of: UUID(), stream: 255), as: number))
            let bytes = Data((0..<5_000).map { UInt8(truncatingIfNeeded: $0 / 7) })
            other.send(bytes, on: number)
            await wait { self.shower.opened.count == 1 }
            let here = shower.opened[0]
            showing.send(bytes, on: here)
            // It's closed only after all of that.
            showing.close(here)
            await wait { heard.closed == [number] && self.showing.count == 0 }
            XCTAssertEqual(heard.received[number], bytes)
            XCTAssertEqual(heard.opened, [number])
            XCTAssertLessThanOrEqual(air.longest, min(size, 512))
            // It closed this one itself, so it isn't told.
            XCTAssertEqual(shower.closed, [])
        }
    }

    func testTheConnectingDeviceCanCloseToo() async {
        let other = StreamConnections { _ in }
        other.start(air.pipe(of: UUID(), stream: 1))
        await wait { self.shower.opened.count == 1 }
        other.send(Data(count: 1000), on: first)
        other.close(first)
        await wait { self.shower.closed == [self.first] }
        XCTAssertEqual(shower.received[first], Data(count: 1000))
        XCTAssertEqual(showing.count, 0)
    }

    func testKeepsDevicesApart() async {
        let heard = Heard()
        let others = StreamConnections { heard.note($0) }
        // Two devices can choose the same number for their stream.
        for _ in 0..<2 { others.start(air.pipe(of: UUID(), stream: 9)) }
        await wait { self.shower.opened.count == 2 && heard.opened.count == 2 }
        for number in shower.opened { showing.send(Data("to \(number)".utf8), on: number) }
        await wait { heard.received.count == 2 }
        XCTAssertEqual(Set(heard.received.values), Set(shower.opened.map { Data("to \($0)".utf8) }))
        // One leaves without a word.
        let gone = heard.opened[0]
        let number = UInt64(String(decoding: heard.received[gone]!, as: UTF8.self).dropFirst(3))!
        others.lost(gone)
        await wait { self.shower.closed == [number] }
        XCTAssertEqual(showing.count, 1)
    }

    /// What a stranger writes can't reach another device's stream, and ends its own.
    func testRefusesEverythingElse() async {
        let (one, two) = (UUID(), UUID())
        // Nothing has begun.
        XCTAssertFalse(air.door.wrote(Data([1, 5, 1]), offset: 0, by: one))
        XCTAssertFalse(air.door.wrote(Data([2, 5]), offset: 0, by: one))
        XCTAssertEqual(showing.count, 0)
        XCTAssertTrue(air.door.wrote(Data([0, 5]), offset: 0, by: one))
        XCTAssertFalse(air.door.wrote(Data([1, 5, 1]), offset: 0, by: two))
        // Of another stream, perhaps from before.
        XCTAssertFalse(air.door.wrote(Data([1, 4, 1]), offset: 0, by: one))
        XCTAssertEqual(shower.closed, [])
        XCTAssertTrue(air.door.wrote(Data([1, 5, 1]), offset: 0, by: one))
        XCTAssertEqual(shower.received, [first: Data([1])])
        var count = 0
        for (wrong, offset) in [(Data(), 0), (Data([7, 5, 1]), 0), (Data([1, 5, 1]), 3), (Data([1, 5]) + Data(count: 511), 0)] {
            XCTAssertTrue(air.door.wrote(Data([0, 5]), offset: 0, by: one))
            count += 1
            XCTAssertEqual(shower.closed.count, count)
            XCTAssertFalse(air.door.wrote(wrong, offset: offset, by: one))
            count += 1
            XCTAssertEqual(shower.closed.count, count)
            XCTAssertEqual(showing.count, 0)
            XCTAssertTrue(air.door.wrote(Data([0, 5]), offset: 0, by: one))
        }
    }

    func testBeginningAgainEndsWhatWasBefore() {
        let device = UUID()
        for stream: UInt8 in 0..<20 { XCTAssertTrue(air.door.wrote(Data([0, stream]), offset: 0, by: device)) }
        XCTAssertEqual(shower.opened.count, 20)
        XCTAssertEqual(shower.closed, shower.opened.dropLast())
        XCTAssertEqual(showing.count, 1)
        air.door.left(device)
        XCTAssertEqual(showing.count, 0)
    }

    func testTakesOnlyAFew() async {
        let devices = (0..<StreamConnections.most + 2).map { _ in UUID() }
        for (count, device) in devices.enumerated() {
            XCTAssertEqual(air.door.wrote(Data([0, 1]), offset: 0, by: device), count < StreamConnections.most)
        }
        XCTAssertEqual(showing.count, StreamConnections.most)
        // Whoever is refused knows at once.
        let heard = Heard()
        let other = StreamConnections { heard.note($0) }
        other.start(air.pipe(of: UUID(), stream: 1))
        await wait { heard.closed == [self.first] }
        XCTAssertEqual(heard.opened, [])
        air.door.allLeft()
        XCTAssertEqual(showing.count, 0)
        XCTAssertTrue(air.door.wrote(Data([0, 1]), offset: 0, by: devices[5]))
    }

    /// A device that confirms nothing can't make this one hold more and more, or keep its connection.
    func testGivesUpOnADeviceThatDoesNotListen() async {
        air.isStuck = true
        XCTAssertTrue(air.door.wrote(Data([0, 1]), offset: 0, by: UUID()))
        showing.send(Data(count: StreamConnections.mostUnsent), on: first)
        XCTAssertEqual(showing.count, 1)
        showing.send(Data([1]), on: first)
        XCTAssertEqual(shower.closed, [first])

        XCTAssertTrue(air.door.wrote(Data([0, 1]), offset: 0, by: UUID()))
        showing.send(Data([1]), on: first + 1)
        showing.close(first + 1)
        XCTAssertEqual(showing.count, 1)
        await wait { self.showing.count == 0 }
    }

    private func wait(until done: () -> Bool) async {
        for _ in 0..<1000 where !done() { try? await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(done())
    }
}

@MainActor
private final class Heard {
    var opened: [UInt64] = []
    var closed: [UInt64] = []
    var received: [UInt64: Data] = [:]

    func note(_ event: Connections.Event) {
        switch event {
        case .opened(let number): opened.append(number)
        case .received(let number, let bytes): received[number, default: Data()] += bytes
        case .closed(let number): closed.append(number)
        case .notAllowed: XCTFail("Bluetooth says nothing about the network")
        }
    }
}

/// Carries values between one device that shows a code and others, later but in order, as the system would.
@MainActor
private final class Air {
    /// How long a value can be.
    var size = 182
    /// Whether nobody confirms what the showing device says.
    var isStuck = false
    private(set) var longest = 0
    private(set) var door: PieceDoor!
    private var pipes: [UUID: PiecePipe] = [:]
    /// The showing device's values that are on their way. Few fit at once.
    private var waiting = 0
    private let most = 3

    init(start: @escaping (PiecePipe) -> Bool) {
        door = PieceDoor(size: { [unowned self] _ in size }, put: { [unowned self] in indicate($0, to: $1) }, start: start)
    }

    /// The other end, on a device that connects.
    func pipe(of device: UUID, stream: UInt8) -> PiecePipe {
        let pipe = PiecePipe(stream: stream, begins: true, radio: .init(size: { [unowned self] in size }, put: { [unowned self] value in
            longest = max(longest, value.count)
            later { air in
                let isTaken = air.door.wrote(value, offset: 0, by: device)
                air.later { if isTaken { $0.pipes[device]?.ready() } else { $0.pipes[device]?.cut() } }
            }
            return true
        }, closed: { [unowned self] _ in
            pipes[device] = nil
            later { $0.door.left(device) }
        }))
        pipes[device] = pipe
        return pipe
    }

    private func indicate(_ value: Data, to device: UUID) -> Bool {
        guard !isStuck, waiting < most else { return false }
        longest = max(longest, value.count)
        waiting += 1
        later { air in
            air.waiting -= 1
            if let pipe = air.pipes[device], let (piece, stream) = Piece.read(value), stream == pipe.stream { pipe.arrived(piece) }
            air.door.ready()
        }
        return true
    }

    private func later(_ act: @escaping @MainActor (Air) -> Void) {
        nonisolated(unsafe) let act = act
        DispatchQueue.main.async { MainActor.assumeIsolated { act(self) } }
    }
}
