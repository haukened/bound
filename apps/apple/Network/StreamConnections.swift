import Foundation

/// Open connections made of two streams, which is what Bluetooth gives. Like `Connections`, it
/// carries bytes and understands none of them.
///
/// Anyone nearby can open one and send anything, so there's a limit to what each can use. Messages
/// are told apart, and limited, by the core.
@MainActor
final class StreamConnections: NSObject {
    /// `Connections` counts from 1 and never gets this far, so both can serve one session.
    static let firstNumber: UInt64 = 1 << 32
    static func isOne(_ number: UInt64) -> Bool { number >= firstNumber }
    /// Fewer than the core takes, so that strangers on Bluetooth leave room for Wi-Fi.
    static let most = 4
    static let mostRead = 4096
    /// More than one session ever says.
    static let mostUnsent = 2 << 20

    private struct Connection {
        let input: InputStream
        let output: OutputStream
        /// Whatever ends the streams when it's gone.
        let owner: AnyObject?
        var unsent = Data()
        /// How many of its streams are open.
        var opened = 0
        var isClosing = false
    }

    private let handle: (Connections.Event) -> Void
    private var open: [UInt64: Connection] = [:]
    private var lastNumber = firstNumber - 1

    init(handle: @escaping (Connections.Event) -> Void) {
        self.handle = handle
    }

    var count: Int { open.count }

    /// A number for a connection that may open later.
    func newNumber() -> UInt64 {
        lastNumber += 1
        return lastNumber
    }

    /// Uses these streams from now on. Returns `false` and closes them if there are too many.
    @discardableResult
    func start(_ input: InputStream, _ output: OutputStream, owner: AnyObject? = nil, as number: UInt64? = nil) -> Bool {
        guard open.count < Self.most else {
            input.close()
            output.close()
            return false
        }
        let number = number ?? newNumber()
        open[number] = Connection(input: input, output: output, owner: owner)
        for stream in [input, output] {
            stream.delegate = self
            stream.schedule(in: .main, forMode: .common)
            stream.open()
        }
        after(.seconds(10), number) { if $1.opened < 2 { $0.lost(number) } }
        return true
    }

    func send(_ bytes: Data, on number: UInt64) {
        guard let connection = open[number], !connection.isClosing else { return }
        guard connection.unsent.count + bytes.count <= Self.mostUnsent else { return lost(number) }
        open[number]?.unsent.append(bytes)
        write(number)
    }

    /// Closes a connection once everything is sent, or after a while if the other side doesn't read.
    func close(_ number: UInt64) {
        guard let connection = open[number], !connection.isClosing else { return }
        open[number]?.isClosing = true
        if connection.unsent.isEmpty { closeSoon(number) }
        after(.seconds(5), number) { link, _ in link.forget(number) }
    }

    func closeAll() {
        for number in open.keys { close(number) }
    }

    /// Gives up on a connection, as if the other side had closed it.
    func lost(_ number: UInt64) {
        guard let connection = open[number] else { return }
        forget(number)
        if !connection.isClosing { handle(.closed(number)) }
    }

    private func happened(_ event: Stream.Event, to stream: Stream) {
        guard let number = open.first(where: { $1.input === stream || $1.output === stream })?.key else { return }
        switch event {
        case .openCompleted:
            open[number]?.opened += 1
            guard open[number]?.opened == 2 else { return }
            handle(.opened(number))
            write(number)
            read(number)
        case .hasBytesAvailable: read(number)
        case .hasSpaceAvailable: write(number)
        case .endEncountered, .errorOccurred: lost(number)
        default: break
        }
    }

    /// Reads a little. If there's more, the stream says so again, and others get their turn first.
    private func read(_ number: UInt64) {
        guard let connection = open[number], connection.opened == 2, !connection.isClosing, connection.input.hasBytesAvailable else { return }
        var bytes = [UInt8](repeating: 0, count: Self.mostRead)
        let count = connection.input.read(&bytes, maxLength: bytes.count)
        if count > 0 { handle(.received(number, Data(bytes.prefix(count)))) } else { lost(number) }
    }

    /// Writes as much as the stream takes now. It says when it takes more.
    private func write(_ number: UInt64) {
        guard var connection = open[number], connection.opened == 2, !connection.unsent.isEmpty else { return }
        while !connection.unsent.isEmpty, connection.output.hasSpaceAvailable {
            let count = connection.unsent.withUnsafeBytes { connection.output.write($0.baseAddress!, maxLength: $0.count) }
            guard count > 0 else { return lost(number) }
            connection.unsent = Data(connection.unsent.dropFirst(count))
        }
        open[number]?.unsent = connection.unsent
        if connection.isClosing, connection.unsent.isEmpty { closeSoon(number) }
    }

    /// Gives the last bytes time to leave.
    private func closeSoon(_ number: UInt64) {
        after(.seconds(1), number) { link, _ in link.forget(number) }
    }

    private func forget(_ number: UInt64) {
        guard let connection = open.removeValue(forKey: number) else { return }
        for stream in [connection.input, connection.output] {
            stream.delegate = nil
            stream.close()
            stream.remove(from: .main, forMode: .common)
        }
    }

    private func after(_ time: Duration, _ number: UInt64, _ act: @escaping @MainActor (StreamConnections, Connection) -> Void) {
        Task { [weak self] in
            try? await Task.sleep(for: time)
            if let self, let connection = self.open[number] { act(self, connection) }
        }
    }
}

extension StreamConnections: @preconcurrency StreamDelegate {
    // The streams are on the main run loop, so this is always called there.
    func stream(_ stream: Stream, handle event: Stream.Event) { happened(event, to: stream) }
}

/// The number that a showing device's Bluetooth channel has, as the other device reads it. Apple's
/// format: two bytes, the lowest first.
struct ChannelNumber: Equatable {
    let value: UInt16

    init(_ value: UInt16) { self.value = value }

    /// Refuses anything that a system wouldn't hand out for an app's channel.
    init?(_ bytes: Data) {
        guard bytes.count == 2, let low = bytes.first, let high = bytes.last else { return nil }
        value = UInt16(high) << 8 | UInt16(low)
        guard (0x80...0xFF).contains(value) else { return nil }
    }

    var bytes: Data { Data([UInt8(value & 0xFF), UInt8(value >> 8)]) }
}
