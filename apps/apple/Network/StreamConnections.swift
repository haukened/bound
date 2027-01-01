import Foundation

/// Open connections over Bluetooth. Like `Connections`, it carries bytes and understands none of them.
///
/// Anyone nearby can open one and send anything, so there's a limit to what each can use. Messages
/// are told apart, and limited, by the core.
@MainActor
final class StreamConnections {
    /// `Connections` counts from 1 and never gets this far, so both can serve one session.
    static let firstNumber: UInt64 = 1 << 32
    static func isOne(_ number: UInt64) -> Bool { number >= firstNumber }
    /// In each direction, so that strangers who connect to this device leave room for the one that it connects to.
    /// Both are fewer than the core takes, which leaves room for Wi-Fi.
    static let most = 3
    /// What Bound itself has to say and the other side hasn't taken. The core's longest message is 8 MiB. What
    /// others send isn't kept here.
    static let mostUnsent = 9 << 20

    private struct Connection {
        let pipe: PiecePipe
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

    /// Uses this from now on. Returns `false` and closes it if there are too many.
    @discardableResult
    func start(_ pipe: PiecePipe, as number: UInt64? = nil) -> Bool {
        guard open.values.count(where: { $0.pipe.begins == pipe.begins }) < Self.most else {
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

    private func happened(_ event: PiecePipe.Event, on number: UInt64) {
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
            unsent = unsent.dropFirst(count)
        }
        open[number]?.unsent = unsent.isEmpty ? Data() : unsent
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
