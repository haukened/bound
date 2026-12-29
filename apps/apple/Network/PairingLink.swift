import Foundation
import Network

/// Finds the other device and carries bytes to and from it over Wi-Fi or a cable. It understands
/// none of them: `Pairing` decides who is trusted.
@MainActor
final class PairingLink {
    enum Event {
        case listening(port: UInt16)
        case connection(Connections.Event)
    }

    private static let service = "_bound-pair._tcp"

    private let handle: (Event) -> Void
    private var connections: Connections!
    private var listener: NWListener?
    private var browser: NWBrowser?
    /// Where the other device may be.
    private var candidates: Set<NWEndpoint> = []
    private var trying: [UInt64: NWEndpoint] = [:]
    /// Connections the other device has answered on.
    private var answered: Set<UInt64> = []
    private var stopped = false

    init(handle: @escaping (Event) -> Void) {
        self.handle = handle
        connections = Connections { [weak self] in self?.happened($0) }
    }

    /// Waits for the other device.
    func listen(as name: String) throws {
        let listener = try NWListener(using: Connections.parameters)
        listener.service = NWListener.Service(name: name, type: Self.service)
        listener.stateUpdateHandler = { [weak self] state in
            MainActor.assumeIsolated {
                guard let self, let port = self.listener?.port?.rawValue else { return }
                switch state {
                case .ready: self.handle(.listening(port: port))
                case .waiting(let error), .failed(let error): self.connections.check(error)
                default: break
                }
            }
        }
        listener.newConnectionHandler = { [weak self] connection in
            MainActor.assumeIsolated { _ = self?.connections.start(connection) }
        }
        self.listener = listener
        listener.start(queue: .main)
    }

    /// Looks for the other device, and keeps connecting to it until stopped.
    func find(at addresses: [PairingAddress], isOther: @escaping @MainActor (String) -> Bool) {
        for address in addresses {
            if let port = NWEndpoint.Port(rawValue: address.port) {
                candidates.insert(.hostPort(host: NWEndpoint.Host(address.ip), port: port))
            }
        }
        let browser = NWBrowser(for: .bonjour(type: Self.service, domain: nil), using: Connections.parameters)
        browser.stateUpdateHandler = { [weak self] state in
            MainActor.assumeIsolated {
                if case .waiting(let error) = state { self?.connections.check(error) }
            }
        }
        browser.browseResultsChangedHandler = { [weak self] results, _ in
            MainActor.assumeIsolated {
                for case .service(let name, let type, let domain, let interface) in results.map(\.endpoint) where isOther(name) {
                    self?.candidates.insert(.service(name: name, type: type, domain: domain, interface: interface))
                }
                self?.connect()
            }
        }
        self.browser = browser
        browser.start(queue: .main)
        connect()
    }

    func send(_ bytes: Data, on number: UInt64) { connections.send(bytes, on: number) }

    /// Closes a connection once everything is sent.
    func close(_ number: UInt64) {
        trying[number] = nil
        connections.close(number)
    }

    func stop() {
        stopped = true
        listener?.cancel()
        browser?.cancel()
        connections.closeAll()
    }

    private func connect() {
        guard !stopped else { return }
        for candidate in candidates where !trying.values.contains(candidate) {
            trying[connections.connect(to: candidate)] = candidate
        }
    }

    private func happened(_ event: Connections.Event) {
        switch event {
        case .opened(let number): expectAnswer(on: number)
        case .received(let number, _): answered.insert(number)
        case .closed(let number):
            after(.milliseconds(500)) { link in
                link.trying[number] = nil
                link.connect()
            }
        case .notAllowed: break
        }
        handle(.connection(event))
    }

    /// Something else may be at an old address. If it says nothing, try the others.
    private func expectAnswer(on number: UInt64) {
        guard trying[number] != nil else { return }
        after(.seconds(5)) { link in
            if !link.answered.contains(number) { link.connections.lost(number) }
        }
    }

    private func after(_ time: Duration, _ act: @escaping @MainActor (PairingLink) -> Void) {
        Task { [weak self] in
            try? await Task.sleep(for: time)
            if let self, !self.stopped { act(self) }
        }
    }
}
