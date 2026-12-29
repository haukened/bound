import XCTest
@testable import Bound

/// What Bluetooth's connections do with a device that nobody trusts yet. Uses streams within this
/// process, so it needs no Bluetooth, and says nothing about the radio.
@MainActor
final class StreamConnectionsTests: XCTestCase {
    private var events: [String] = []
    private var received = Data()
    private lazy var connections = StreamConnections { [weak self] in self?.note($0) }
    private let number = StreamConnections.firstNumber

    override func setUp() async throws { continueAfterFailure = false }

    /// Everything arrives, in order, whatever size the pieces are and however little fits at once.
    func testCarriesBytesBothWaysThenCloses() async {
        var theirs = Data()
        var isClosed = false
        let other = StreamConnections { event in
            switch event {
            case .received(_, let bytes): theirs += bytes
            case .closed: isClosed = true
            default: break
            }
        }
        let (one, two) = streams(size: 100)
        XCTAssertTrue(connections.start(one.input, one.output))
        XCTAssertTrue(other.start(two.input, two.output))
        let bytes = Data((0..<50_000).map { UInt8(truncatingIfNeeded: $0 / 7) })
        // Before it's even open.
        connections.send(bytes.prefix(10), on: number)
        connections.send(bytes.dropFirst(10), on: number)
        other.send(bytes, on: number)
        await wait { self.received == bytes }
        connections.close(number)
        await wait { isClosed }
        XCTAssertEqual(theirs, bytes)
        // It closed this one itself, so it isn't told.
        XCTAssertEqual(events, ["opened"])
        XCTAssertEqual(connections.count, 0)
    }

    func testSaysWhenTheOtherSideCloses() async {
        let (one, two) = streams(size: 100)
        connections.start(one.input, one.output)
        two.input.open()
        two.output.open()
        await wait { self.events == ["opened"] }
        two.input.close()
        two.output.close()
        await wait { self.events == ["opened", "closed"] }
        XCTAssertEqual(connections.count, 0)
        connections.send(Data([1]), on: number)
        connections.close(number)
        connections.lost(number)
        XCTAssertEqual(events, ["opened", "closed"])
    }

    /// A device that never reads can't make this one hold more and more, or keep its connection.
    func testGivesUpOnADeviceThatDoesNotRead() async {
        let (one, two) = streams(size: 100)
        connections.start(one.input, one.output)
        two.input.open()
        two.output.open()
        await wait { self.events == ["opened"] }
        connections.send(Data(count: StreamConnections.mostUnsent), on: number)
        XCTAssertEqual(connections.count, 1)
        connections.send(Data(count: 200), on: number)
        XCTAssertEqual(events, ["opened", "closed"])

        let (three, four) = streams(size: 100)
        connections.start(three.input, three.output)
        four.input.open()
        four.output.open()
        await wait { self.events.count == 3 }
        connections.send(Data(count: 1000), on: number + 1)
        connections.close(number + 1)
        XCTAssertEqual(connections.count, 1)
        await wait { self.connections.count == 0 }
    }

    func testTakesOnlyAFew() {
        var others: [Any] = []
        for count in 1...StreamConnections.most + 2 {
            let (one, two) = streams(size: 100)
            others.append(two)
            XCTAssertEqual(connections.start(one.input, one.output), count <= StreamConnections.most)
        }
        XCTAssertEqual(connections.count, StreamConnections.most)
        connections.lost(number)
        let (one, _) = streams(size: 100)
        XCTAssertTrue(connections.start(one.input, one.output))
    }

    func testReadsOnlyAppsChannelNumbers() {
        XCTAssertEqual(ChannelNumber(0xC0).bytes, Data([0xC0, 0]))
        XCTAssertEqual(ChannelNumber(Data([0xC0, 0])), ChannelNumber(0xC0))
        // Part of other data, whose first index isn't 0.
        XCTAssertEqual(ChannelNumber(Data([9, 0x80, 0]).dropFirst()), ChannelNumber(0x80))
        for wrong: [UInt8] in [[], [0xC0], [0, 0xC0], [0x7F, 0], [0, 1], [0xFF, 0xFF], [0xC0, 0, 0]] {
            XCTAssertNil(ChannelNumber(Data(wrong)), "\(wrong)")
        }
    }

    private func note(_ event: Connections.Event) {
        switch event {
        case .opened: events.append("opened")
        case .received(_, let bytes): received += bytes
        case .closed: events.append("closed")
        case .notAllowed: XCTFail("Streams don't know about permissions")
        }
    }

    private typealias Ends = (input: InputStream, output: OutputStream)

    /// Two ends of one channel that holds this many bytes each way.
    private func streams(size: Int) -> (Ends, Ends) {
        func pipe() -> Ends {
            var input: InputStream?
            var output: OutputStream?
            Stream.getBoundStreams(withBufferSize: size, inputStream: &input, outputStream: &output)
            return (input!, output!)
        }
        let (there, back) = (pipe(), pipe())
        return ((back.input, there.output), (there.input, back.output))
    }

    private func wait(until done: () -> Bool) async {
        for _ in 0..<1000 where !done() { try? await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(done())
    }
}
