import Foundation
import Network

/// How `Nearby` reaches other devices. Tests have one without a network.
@MainActor
protocol Link: AnyObject {
    func start(as name: String) throws
    /// Advertises another name from now on.
    func rename(to name: String)
    /// Connects to the device that advertises this name, if it still does.
    func connect(to name: String) -> UInt64?
    func send(_ bytes: Data, on number: UInt64)
    /// Acts once everything given to `send` is on its way.
    func whenSent(on number: UInt64, _ act: @escaping () -> Void)
    /// Stops reading from a connection for a while.
    func hold(_ number: UInt64, _ isHeld: Bool)
    func close(_ number: UInt64)
    func closeAll(except kept: UInt64?)
    func stop()
}

/// Advertises this device to its owner's others, and lists the names that others advertise.
@MainActor
final class NearbyLink: Link {
    enum Event {
        /// Every name on the network now, Bound's or not.
        case names(Set<String>)
        case connection(Connections.Event)
    }

    private static let service = "_bound._tcp"
    /// More than an owner has devices nearby. Further connections are refused.
    private static let mostConnections = 16

    private let handle: (Event) -> Void
    private var connections: Connections!
    private var listener: NWListener?
    private var browser: NWBrowser?
    private var endpoints: [String: NWEndpoint] = [:]

    init(handle: @escaping (Event) -> Void) {
        self.handle = handle
        connections = Connections { [weak self] in self?.handle(.connection($0)) }
    }

    func start(as name: String) throws {
        let listener = try NWListener(using: Connections.parameters)
        listener.service = NWListener.Service(name: name, type: Self.service)
        listener.stateUpdateHandler = { [weak self] state in
            MainActor.assumeIsolated {
                if case .waiting(let error) = state { self?.connections.check(error) }
            }
        }
        listener.newConnectionHandler = { [weak self] connection in
            MainActor.assumeIsolated {
                guard let self, self.connections.count < Self.mostConnections else { return connection.cancel() }
                self.connections.start(connection)
            }
        }
        self.listener = listener
        listener.start(queue: .main)

        let browser = NWBrowser(for: .bonjour(type: Self.service, domain: nil), using: Connections.parameters)
        browser.stateUpdateHandler = { [weak self] state in
            MainActor.assumeIsolated {
                if case .waiting(let error) = state { self?.connections.check(error) }
            }
        }
        browser.browseResultsChangedHandler = { [weak self] results, _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.endpoints = [:]
                for result in results {
                    if case .service(let name, _, _, _) = result.endpoint { self.endpoints[name] = result.endpoint }
                }
                self.handle(.names(Set(self.endpoints.keys)))
            }
        }
        self.browser = browser
        browser.start(queue: .main)
    }

    func rename(to name: String) {
        listener?.service = NWListener.Service(name: name, type: Self.service)
    }

    func connect(to name: String) -> UInt64? {
        endpoints[name].map(connections.connect)
    }

    func send(_ bytes: Data, on number: UInt64) { connections.send(bytes, on: number) }
    func whenSent(on number: UInt64, _ act: @escaping () -> Void) { connections.whenSent(on: number, act) }
    func hold(_ number: UInt64, _ isHeld: Bool) { connections.hold(number, isHeld) }
    func close(_ number: UInt64) { connections.close(number) }
    func closeAll(except kept: UInt64?) { connections.closeAll(except: kept) }

    func stop() {
        listener?.cancel()
        browser?.cancel()
        connections.closeAll()
    }
}
