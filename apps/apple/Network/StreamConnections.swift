import Foundation

/// Something that carries bytes both ways in order, and ends.
@MainActor
protocol Pipe: AnyObject {
    var handle: ((PipeEvent) -> Void)? { get set }
    func open()
    /// Takes as many of these bytes as there's room for now, and says how many. `nil` if it's broken.
    func write(_ bytes: Data) -> Int?
    /// Nothing more will be written.
    func finish()
    func close()
}

enum PipeEvent {
    case opened
    case received(Data)
    /// It takes more bytes now.
    case hasSpace
    /// The other side closed it, or it broke.
    case ended
}

/// Open connections over Bluetooth. Like `Connections`, it carries bytes and understands none of them.
///
/// Anyone nearby can open one and send anything, so there's a limit to what each can use. Messages
/// are told apart, and limited, by the core.
@MainActor
final class StreamConnections {
    /// `Connections` counts from 1 and never gets this far, so both can serve one session.
    static let firstNumber: UInt64 = 1 << 32
    static func isOne(_ number: UInt64) -> Bool { number >= firstNumber }
    /// Fewer than the core takes, so that strangers on Bluetooth leave room for Wi-Fi.
    static let most = 4
    /// What Bound itself has to say and the other side hasn't taken. The core's longest message is 8 MiB. What
    /// others send isn't kept here.
    static let mostUnsent = 9 << 20

    private struct Connection {
        let pipe: any Pipe
        var unsent = Data()
        var isOpen = false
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

    @discardableResult
    func start(_ input: InputStream, _ output: OutputStream, owner: AnyObject? = nil, as number: UInt64? = nil) -> Bool {
        start(StreamPipe(input, output, owner: owner), as: number)
    }

    /// Uses this from now on. Returns `false` and closes it if there are too many.
    @discardableResult
    func start(_ pipe: any Pipe, as number: UInt64? = nil) -> Bool {
        guard open.count < Self.most else {
            pipe.close()
            return false
        }
        let number = number ?? newNumber()
        open[number] = Connection(pipe: pipe)
        pipe.handle = { [weak self] in self?.happened($0, on: number) }
        after(.seconds(10), number) { if !$1.isOpen { $0.lost(number) } }
        pipe.open()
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

    private func happened(_ event: PipeEvent, on number: UInt64) {
        guard let connection = open[number] else { return }
        switch event {
        case .opened:
            open[number]?.isOpen = true
            handle(.opened(number))
            write(number)
        case .received(let bytes): if !connection.isClosing { handle(.received(number, bytes)) }
        case .hasSpace: write(number)
        case .ended: lost(number)
        }
    }

    /// Writes as much as there's room for now. `hasSpace` says when there's more.
    private func write(_ number: UInt64) {
        guard let connection = open[number], connection.isOpen, !connection.unsent.isEmpty else { return }
        var unsent = connection.unsent
        while !unsent.isEmpty {
            guard let count = connection.pipe.write(unsent) else { return lost(number) }
            if count == 0 { break }
            unsent = Data(unsent.dropFirst(count))
        }
        open[number]?.unsent = unsent
        if connection.isClosing, unsent.isEmpty { closeSoon(number) }
    }

    /// Gives the last bytes time to leave.
    private func closeSoon(_ number: UInt64) {
        open[number]?.pipe.finish()
        after(.seconds(1), number) { link, _ in link.forget(number) }
    }

    private func forget(_ number: UInt64) {
        guard let pipe = open.removeValue(forKey: number)?.pipe else { return }
        pipe.handle = nil
        pipe.close()
    }

    private func after(_ time: Duration, _ number: UInt64, _ act: @escaping @MainActor (StreamConnections, Connection) -> Void) {
        Task { [weak self] in
            try? await Task.sleep(for: time)
            if let self, let connection = self.open[number] { act(self, connection) }
        }
    }
}

/// Two streams of the system, which is what it makes of a Bluetooth channel.
@MainActor
private final class StreamPipe: NSObject, Pipe {
    private static let mostRead = 4096

    var handle: ((PipeEvent) -> Void)?
    private let input: InputStream
    private let output: OutputStream
    /// Whatever ends the streams when it's gone.
    private let owner: AnyObject?
    /// How many of the two are open.
    private var opened = 0

    init(_ input: InputStream, _ output: OutputStream, owner: AnyObject?) {
        (self.input, self.output, self.owner) = (input, output, owner)
    }

    func open() {
        for stream in [input, output] {
            stream.delegate = self
            stream.schedule(in: .main, forMode: .common)
            stream.open()
        }
    }

    func write(_ bytes: Data) -> Int? {
        guard output.hasSpaceAvailable else { return 0 }
        let count = bytes.withUnsafeBytes { output.write($0.baseAddress!, maxLength: $0.count) }
        return count > 0 ? count : nil
    }

    /// Closing says it.
    func finish() {}

    func close() {
        for stream in [input, output] {
            stream.delegate = nil
            stream.close()
            stream.remove(from: .main, forMode: .common)
        }
    }

    /// Reads a little. If there's more, the stream says so again, and others get their turn first.
    private func read() {
        guard opened == 2, input.hasBytesAvailable else { return }
        var bytes = [UInt8](repeating: 0, count: Self.mostRead)
        let count = input.read(&bytes, maxLength: bytes.count)
        handle?(count > 0 ? .received(Data(bytes.prefix(count))) : .ended)
    }
}

extension StreamPipe: @preconcurrency StreamDelegate {
    // The streams are on the main run loop, so this is always called there.
    func stream(_ stream: Stream, handle event: Stream.Event) {
        switch event {
        case .openCompleted:
            opened += 1
            guard opened == 2 else { return }
            handle?(.opened)
            read()
        case .hasBytesAvailable: read()
        case .hasSpaceAvailable: if opened == 2 { handle?(.hasSpace) }
        case .endEncountered, .errorOccurred: handle?(.ended)
        default: break
        }
    }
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
