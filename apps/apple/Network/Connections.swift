import Foundation
import Network

/// Open connections, each with a number. It carries bytes and understands none of them.
@MainActor
final class Connections {
    enum Event {
        case opened(UInt64)
        case received(UInt64, Data)
        /// Closed by the other side, or it never opened. Not sent after `close`.
        case closed(UInt64)
        /// The user turned off Local Network for Bound.
        case notAllowed
    }

    private let handle: (Event) -> Void
    private var open: [UInt64: NWConnection] = [:]
    private var lastNumber: UInt64 = 0
    /// How many sends the network hasn't taken yet, and what to do once it has.
    private var unsent: [UInt64: (count: Int, then: (() -> Void)?)] = [:]
    /// Connections that aren't read from now, and whether they were about to be.
    private var held: [UInt64: Bool] = [:]

    init(handle: @escaping (Event) -> Void) {
        self.handle = handle
    }

    var count: Int { open.count }

    /// How Bound connects to devices nearby.
    static var parameters: NWParameters {
        let tcp = NWProtocolTCP.Options()
        tcp.noDelay = true
        tcp.connectionTimeout = 5
        let parameters = NWParameters(tls: nil, tcp: tcp)
        parameters.prohibitedInterfaceTypes = [.cellular]
        // Lets two Apple devices find each other without sharing a network.
        parameters.includePeerToPeer = true
        return parameters
    }

    func connect(to endpoint: NWEndpoint) -> UInt64 {
        start(NWConnection(to: endpoint, using: Self.parameters))
    }

    @discardableResult
    func start(_ connection: NWConnection) -> UInt64 {
        lastNumber += 1
        let number = lastNumber
        open[number] = connection
        connection.stateUpdateHandler = { [weak self] state in
            MainActor.assumeIsolated {
                switch state {
                case .ready:
                    self?.handle(.opened(number))
                    self?.receive(from: connection, number)
                case .waiting(let error):
                    self?.check(error)
                    self?.lost(number)
                case .failed, .cancelled: self?.lost(number)
                default: break
                }
            }
        }
        connection.start(queue: .main)
        return number
    }

    func send(_ bytes: Data, on number: UInt64) {
        guard let connection = open[number] else { return }
        unsent[number, default: (0, nil)].count += 1
        connection.send(content: bytes, completion: .contentProcessed { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, var state = self.unsent[number] else { return }
                state.count -= 1
                let then = state.count == 0 ? state.then : nil
                if state.count == 0 { state.then = nil }
                self.unsent[number] = state
                then?()
            }
        })
    }

    /// Calls this once the network has taken everything so far, so that a slow one isn't flooded.
    func whenSent(on number: UInt64, _ act: @escaping () -> Void) {
        guard open[number] != nil else { return }
        if unsent[number]?.count ?? 0 == 0 { act() } else { unsent[number]?.then = act }
    }

    /// Stops reading from a connection, which slows the other side down, or goes on.
    func hold(_ number: UInt64, _ isHeld: Bool) {
        if isHeld {
            if held[number] == nil { held[number] = false }
        } else if held.removeValue(forKey: number) == true, let connection = open[number] {
            receive(from: connection, number)
        }
    }

    /// Closes a connection once everything is sent.
    func close(_ number: UInt64) {
        guard let connection = forget(number) else { return }
        connection.stateUpdateHandler = nil
        connection.send(content: nil, contentContext: .finalMessage, isComplete: true, completion: .contentProcessed { _ in
            // Gives the last bytes time to leave before the connection is torn down.
            DispatchQueue.main.asyncAfter(deadline: .now() + 1) { connection.cancel() }
        })
    }

    func closeAll(except kept: UInt64? = nil) {
        for number in open.keys where number != kept { close(number) }
    }

    /// Gives up on a connection, as if the other side had closed it.
    func lost(_ number: UInt64) {
        guard let connection = forget(number) else { return }
        connection.stateUpdateHandler = nil
        connection.cancel()
        handle(.closed(number))
    }

    private func forget(_ number: UInt64) -> NWConnection? {
        (unsent[number], held[number]) = (nil, nil)
        return open.removeValue(forKey: number)
    }

    /// Finds out whether an error means that Local Network is off.
    func check(_ error: NWError) {
        if case .dns(let code) = error, code == kDNSServiceErr_PolicyDenied { handle(.notAllowed) }
    }

    private func receive(from connection: NWConnection, _ number: UInt64) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 1 << 18) { [weak self] data, _, isComplete, error in
            MainActor.assumeIsolated {
                guard let self, self.open[number] != nil else { return }
                if let data, !data.isEmpty { self.handle(.received(number, data)) }
                if isComplete || error != nil {
                    self.lost(number)
                } else if self.held[number] != nil {
                    self.held[number] = true
                } else {
                    self.receive(from: connection, number)
                }
            }
        }
    }
}
