import XCTest
@testable import Bound

/// How a stream travels over Bluetooth, and what becomes of a device that nobody trusts yet. The air here is an
/// object, so this needs no Bluetooth, and says nothing about the radio.
@MainActor
final class PiecesTests: XCTestCase {
    private let first = StreamConnections.firstNumber
    /// The device that shows a code, and what it heard on each connection.
    private var shower = Heard()
    private lazy var showing = StreamConnections { [weak self] in self?.shower.note($0) }
    private lazy var air = Air { [weak self] in self?.showing.start($0) ?? false }

    /// Everything arrives, in order, however short the values are and however few the radio takes.
    func testCarriesBytesBothWaysThenCloses() async throws {
        for (size, length) in [(20, 5_000), (182, 50_000), (2000, 200_000)] {
            shower = Heard()
            air.size = size
            let heard = Heard()
            let other = StreamConnections { heard.note($0) }
            let number = other.newNumber()
            XCTAssertTrue(other.start(air.pipe(of: UUID(), stream: 255), as: number))
            let bytes = Data((0..<length).map { UInt8(truncatingIfNeeded: $0 / 7) })
            // Before it's even open.
            other.send(bytes.prefix(10), on: number)
            other.send(bytes.dropFirst(10), on: number)
            try await wait { self.shower.opened.count == 1 }
            let here = shower.opened[0]
            showing.send(bytes, on: here)
            // It's closed only after all of that.
            showing.close(here)
            try await wait { heard.closed == [number] && self.showing.count == 0 }
            XCTAssertEqual(heard.received[number], bytes)
            XCTAssertEqual(heard.opened, [number])
            XCTAssertLessThanOrEqual(air.longest, min(size, 512))
            // It closed this one itself, so it isn't told.
            XCTAssertEqual(shower.closed, [])
        }
    }

    func testTheConnectingDeviceCanCloseToo() async throws {
        let other = StreamConnections { _ in }
        other.start(air.pipe(of: UUID(), stream: 1))
        try await wait { self.shower.opened.count == 1 }
        other.send(Data(count: 1000), on: first)
        other.close(first)
        try await wait { self.shower.closed == [self.first] }
        XCTAssertEqual(shower.received[first], Data(count: 1000))
        XCTAssertEqual(showing.count, 0)
        // Nothing more is said about it.
        showing.send(Data([1]), on: first)
        showing.close(first)
        showing.lost(first)
        XCTAssertEqual(shower.closed, [first])
    }

    func testKeepsDevicesApart() async throws {
        let heard = Heard()
        let others = StreamConnections { heard.note($0) }
        // Two devices can choose the same number for their stream.
        for _ in 0..<2 { others.start(air.pipe(of: UUID(), stream: 9)) }
        try await wait { self.shower.opened.count == 2 && heard.opened.count == 2 }
        for number in shower.opened { showing.send(Data("to \(number)".utf8), on: number) }
        try await wait { heard.received.count == 2 }
        XCTAssertEqual(Set(heard.received.values), Set(shower.opened.map { Data("to \($0)".utf8) }))
        // One leaves without a word.
        let gone = heard.opened[0]
        let number = UInt64(String(decoding: heard.received[gone]!, as: UTF8.self).dropFirst(3))!
        others.lost(gone)
        try await wait { self.shower.closed == [number] }
        XCTAssertEqual(showing.count, 1)
    }

    /// What a stranger writes can't reach another device's stream, and ends its own.
    func testRefusesEverythingElse() {
        let (one, two) = (UUID(), UUID())
        // Nothing has begun.
        write([1, 5, 0, 1], one)
        write([2, 5, 0], one)
        XCTAssertEqual(showing.count, 0)
        write([0, 5, 0], one)
        write([1, 5, 0, 1], two)
        // Of another stream, perhaps from before.
        write([1, 4, 0, 1], one)
        XCTAssertEqual(shower.received, [:])
        write([1, 5, 0, 1], one)
        XCTAssertEqual(shower.received, [first: Data([1])])
        write([2, 5, 1], one)
        XCTAssertEqual(shower.closed, [first])
        // No piece, a later part of a long value, and one that's too long.
        let noPieces: [([UInt8], Int)] = [([], 0), ([7, 5, 1], 0), ([1, 5, 1, 1], 3), ([1, 5, 1] + Array(repeating: 0, count: 510), 0)]
        // One is missing, came already, or ends too early. Room that's no more than before, and more than anyone has.
        let wrong: [[UInt8]] = [[1, 5, 2, 1], [1, 5, 0, 1], [2, 5, 2], [3, 5, 8], [3, 5, 7], [3, 5, 33], [3, 5, 255]]
        for (value, offset, isPiece) in noPieces.map({ ($0, $1, false) }) + wrong.map({ ($0, 0, true) }) {
            let before = shower.closed.count
            write([0, 5, 0], one)
            write([1, 5, 0, 1], one)
            XCTAssertEqual(showing.count, 1)
            XCTAssertEqual(air.door.wrote(Data(value), offset: offset, by: one), isPiece)
            XCTAssertEqual(shower.closed.count, before + 1, "\(value)")
            XCTAssertEqual(showing.count, 0)
        }
    }

    /// The other device has to make room, however much the radio takes.
    func testSendsNoMoreThanTheOtherDeviceTakes() {
        (air.most, air.size) = (.max, 20)
        let device = UUID()
        write([0, 1, 0], device)
        showing.send(Data(count: 17 * 300), on: first)
        XCTAssertEqual(air.waiting, 8)
        write([3, 1, 10], device)
        XCTAssertEqual(air.waiting, 10)
        for room: UInt8 in [42, 74, 106, 138, 170, 202, 234, 10, 42, 74] { write([3, 1, room], device) }
        XCTAssertEqual(air.waiting, 300)
        XCTAssertEqual(shower.closed, [])
    }

    /// A stranger gets 4 KiB of room, and no more by not waiting for it.
    func testGivesRoomOnlyForWhatItTook() {
        air.isStuck = true
        let device = UUID()
        write([0, 1, 0], device)
        for number: UInt8 in 0..<8 { write([1, 1, number] + Array(repeating: 1, count: 509), device) }
        XCTAssertEqual(showing.count, 1)
        XCTAssertEqual(shower.received[first]?.count, 4072)
        write([1, 1, 8, 1], device)
        XCTAssertEqual(shower.closed, [first])
    }

    /// Whatever goes wrong with a piece, either way, ends the connection on both sides. What came until then is
    /// right, and the next connection works.
    func testAStreamWithAGapIsOver() async throws {
        let bytes = Data((0..<30_000).map { UInt8(truncatingIfNeeded: $0 / 100) })
        for harm in [Air.Harm.lost, .twice, .late] {
            for isWritten in [true, false] {
                (shower, air.harm) = (Heard(), nil)
                let (heard, device) = (Heard(), UUID())
                let other = StreamConnections { heard.note($0) }
                let one = other.newNumber()
                other.start(air.pipe(of: device, stream: 1), as: one)
                try await wait { self.shower.opened.count == 1 && heard.opened == [one] }
                let here = shower.opened[0]
                air.harm = (harm, isWritten, 20)
                if isWritten { other.send(bytes, on: one) } else { showing.send(bytes, on: here) }
                try await wait { heard.closed == [one] && self.shower.closed == [here] }
                let got = (isWritten ? shower.received[here] : heard.received[one]) ?? Data()
                XCTAssertTrue(!got.isEmpty && got.count < bytes.count && bytes.starts(with: got), "\(harm)")
                XCTAssertNil(air.harm)

                let two = other.newNumber()
                other.start(air.pipe(of: device, stream: 2), as: two)
                other.send(bytes, on: two)
                try await wait { self.shower.opened.count == 2 && self.shower.received[self.shower.opened[1]]?.count ?? 0 >= bytes.count }
                XCTAssertEqual(shower.received[shower.opened[1]], bytes)
                other.close(two)
                try await wait { self.showing.count == 0 && other.count == 0 }
            }
        }
    }

    /// One who takes nothing doesn't keep the others waiting.
    func testAStalledDeviceHoldsUpNobody() async throws {
        write([0, 1, 0], UUID())
        showing.send(Data(count: 100_000), on: first)
        let heard = Heard()
        let other = StreamConnections { heard.note($0) }
        let number = other.newNumber()
        other.start(air.pipe(of: UUID(), stream: 1), as: number)
        try await wait { self.shower.opened.count == 2 }
        showing.send(Data(count: 100_000), on: first + 1)
        try await wait { heard.received[number]?.count == 100_000 }
        XCTAssertEqual(showing.count, 2)
    }

    /// The longest message that the core has: 8 MiB and a little.
    func testCarriesTheLongestMessage() async throws {
        (air.size, air.most) = (512, 30)
        let heard = Heard()
        let other = StreamConnections { heard.note($0) }
        other.start(air.pipe(of: UUID(), stream: 1))
        try await wait { self.shower.opened.count == 1 }
        showing.send(Data(repeating: 7, count: (8 << 20) + (128 << 10)), on: first)
        try await wait { heard.received[self.first]?.count == (8 << 20) + (128 << 10) }
        XCTAssertEqual(shower.closed, [])
    }

    func testBeginningAgainEndsWhatWasBefore() {
        let device = UUID()
        for stream: UInt8 in 0..<20 { XCTAssertTrue(air.door.wrote(Data([0, stream, 0]), offset: 0, by: device)) }
        XCTAssertEqual(shower.opened.count, 20)
        XCTAssertEqual(shower.closed, shower.opened.dropLast())
        XCTAssertEqual(showing.count, 1)
        air.door.left(device)
        XCTAssertEqual(showing.count, 0)
    }

    func testTakesOnlyAFew() async throws {
        let devices = (0..<StreamConnections.most + 2).map { _ in UUID() }
        for (count, device) in devices.enumerated() {
            XCTAssertEqual(air.door.wrote(Data([0, 1, 0]), offset: 0, by: device), count < StreamConnections.most)
        }
        XCTAssertEqual(showing.count, StreamConnections.most)
        // They don't keep this device from connecting itself.
        let another = StreamConnections { _ in }
        let there = Air { another.start($0) }
        for count in 1...StreamConnections.most + 1 { XCTAssertEqual(showing.start(there.pipe(of: UUID(), stream: 1)), count <= StreamConnections.most) }
        showing.closeAll()
        try await wait { self.showing.count == 0 }
        for device in devices.dropLast(2) { XCTAssertTrue(air.door.wrote(Data([0, 1, 0]), offset: 0, by: device)) }
        // Whoever is refused knows at once.
        let heard = Heard()
        let other = StreamConnections { heard.note($0) }
        other.start(air.pipe(of: UUID(), stream: 1))
        try await wait { heard.closed == [self.first] }
        XCTAssertEqual(heard.opened, [])
        air.door.allLeft()
        XCTAssertEqual(showing.count, 0)
        XCTAssertTrue(air.door.wrote(Data([0, 1, 0]), offset: 0, by: devices[4]))
    }

    /// A device that confirms nothing can't make this one hold more and more, or keep its connection.
    func testGivesUpOnADeviceThatDoesNotListen() async throws {
        air.isStuck = true
        XCTAssertTrue(air.door.wrote(Data([0, 1, 0]), offset: 0, by: UUID()))
        showing.send(Data(count: StreamConnections.mostUnsent), on: first)
        XCTAssertEqual(showing.count, 1)
        showing.send(Data([1]), on: first)
        XCTAssertEqual(shower.closed, [first])

        XCTAssertTrue(air.door.wrote(Data([0, 1, 0]), offset: 0, by: UUID()))
        showing.send(Data([1]), on: first + 1)
        showing.close(first + 1)
        XCTAssertEqual(showing.count, 1)
        try await wait { self.showing.count == 0 }
    }

    private func write(_ value: [UInt8], _ device: UUID) { _ = air.door.wrote(Data(value), offset: 0, by: device) }

    /// A failed assertion would stop the test in the middle of this, and it would hang.
    private func wait(line: UInt = #line, until done: () -> Bool) async throws {
        for _ in 0..<1000 where !done() { try? await Task.sleep(for: .milliseconds(20)) }
        if !done() { throw Late(what: "line \(line)") }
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

/// Carries values between one device that others connect to and those others, later but in order, as the system would. It takes
/// few at once.
@MainActor
final class Air {
    enum Harm { case lost, twice, late }

    /// How long a value can be.
    var size = 182
    /// How many pieces without an answer are on their way at once.
    var most = 3
    /// Whether it takes nothing more from the showing device.
    var isStuck = false
    /// What happens to a piece with bytes, whether that's one that's written, and how many come before it.
    var harm: (what: Harm, isWritten: Bool, after: Int)?
    private(set) var longest = 0
    private(set) var door: PieceDoor!
    /// Those from the showing device that are on their way, and those to it.
    private(set) var waiting = 0
    private var waitingThere = 0
    private var pipes: [UUID: PiecePipe] = [:]
    /// Arrives after the next one.
    private var late: (() -> Void)?

    init(start: @escaping (PiecePipe) -> Bool) {
        door = PieceDoor(size: { [unowned self] _ in size }, put: { [unowned self] in notify($0, to: $1) }, start: start)
    }

    /// The other end, on a device that connects.
    func pipe(of device: UUID, stream: UInt8) -> PiecePipe {
        let pipe = PiecePipe(stream: stream, begins: true, radio: .init(size: { [unowned self] in size }, put: { [unowned self] piece in
            longest = max(longest, piece.value.count)
            if piece.kind == .begin {
                later { air in
                    let isTaken = air.door.wrote(piece.value, offset: 0, by: device)
                    air.later { if isTaken { $0.pipes[device]?.begun() } else { $0.pipes[device]?.cut() } }
                }
                return true
            }
            guard waitingThere < most else { return false }
            waitingThere += 1
            later { air in
                air.waitingThere -= 1
                air.arrive(piece, isWritten: true) { _ = air.door.wrote(piece.value, offset: 0, by: device) }
                for pipe in air.pipes.values { pipe.ready() }
            }
            return true
        }, closed: { [unowned self] pipe in
            if pipes[device] === pipe { pipes[device] = nil }
        }))
        pipes[device] = pipe
        return pipe
    }

    private func notify(_ piece: Piece, to device: UUID) -> Bool {
        guard !isStuck, waiting < most else { return false }
        longest = max(longest, piece.value.count)
        waiting += 1
        later { air in
            air.waiting -= 1
            air.arrive(piece, isWritten: false) {
                if let pipe = air.pipes[device], piece.stream == pipe.stream { pipe.arrived(piece) }
            }
            air.door.ready()
        }
        return true
    }

    private func arrive(_ piece: Piece, isWritten: Bool, _ act: @escaping () -> Void) {
        if let harm, harm.isWritten == isWritten, piece.kind == .bytes {
            if harm.after > 0 {
                self.harm?.after -= 1
            } else {
                self.harm = nil
                switch harm.what {
                case .lost: return
                case .twice: act()
                case .late:
                    late = act
                    return
                }
            }
        }
        act()
        late?()
        late = nil
    }

    private func later(_ act: @escaping @MainActor (Air) -> Void) {
        DispatchQueue.main.async { MainActor.assumeIsolated { act(self) } }
    }
}
