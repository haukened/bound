import Foundation
import Network

/// Finds the other device and carries bytes to and from it over Wi-Fi or a cable. It understands
/// none of them: `Pairing` decides who is trusted.
@MainActor
final class PairingLink {
    enum Event {
        case listening(port: UInt16)
        case opened(UInt64)
        case received(UInt64, Data)
        case closed(UInt64)
        /// The user turned off Local Network for Bound.
        case notAllowed
    }

    private static let service = "_bound-pair._tcp"

    private let handle: (Event) -> Void
    private var listener: NWListener?
    private var browser: NWBrowser?
    private var connections: [UInt64: NWConnection] = [:]
    /// Where the other device may be.
    private var candidates: Set<NWEndpoint> = []
    private var trying: [UInt64: NWEndpoint] = [:]
    /// Connections the other device has answered on.
    private var answered: Set<UInt64> = []
    private var lastNumber: UInt64 = 0
    private var stopped = false

    init(handle: @escaping (Event) -> Void) {
        self.handle = handle
    }

    /// Waits for the other device.
    func listen(as name: String) throws {
        let listener = try NWListener(using: Self.parameters)
        listener.service = NWListener.Service(name: name, type: Self.service)
        listener.stateUpdateHandler = { [weak self] state in
            MainActor.assumeIsolated {
                guard let self, let port = self.listener?.port?.rawValue else { return }
                switch state {
                case .ready: self.handle(.listening(port: port))
                case .waiting(let error), .failed(let error): self.check(error)
                default: break
                }
            }
        }
        listener.newConnectionHandler = { [weak self] connection in
            MainActor.assumeIsolated { _ = self?.start(connection) }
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
        let browser = NWBrowser(for: .bonjour(type: Self.service, domain: nil), using: Self.parameters)
        browser.stateUpdateHandler = { [weak self] state in
            MainActor.assumeIsolated {
                if case .waiting(let error) = state { self?.check(error) }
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

    func send(_ bytes: Data, on number: UInt64) {
        connections[number]?.send(content: bytes, completion: .idempotent)
    }

    /// Closes a connection once everything is sent.
    func close(_ number: UInt64) {
        guard let connection = connections.removeValue(forKey: number) else { return }
        trying[number] = nil
        connection.stateUpdateHandler = nil
        connection.send(content: nil, contentContext: .finalMessage, isComplete: true, completion: .contentProcessed { _ in
            // Gives the last bytes time to leave before the connection is torn down.
            DispatchQueue.main.asyncAfter(deadline: .now() + 1) { connection.cancel() }
        })
    }

    func stop() {
        stopped = true
        listener?.cancel()
        browser?.cancel()
        for number in connections.keys { close(number) }
    }

    private static var parameters: NWParameters {
        let tcp = NWProtocolTCP.Options()
        tcp.noDelay = true
        tcp.connectionTimeout = 5
        let parameters = NWParameters(tls: nil, tcp: tcp)
        parameters.prohibitedInterfaceTypes = [.cellular]
        // Lets two Apple devices find each other without sharing a network.
        parameters.includePeerToPeer = true
        return parameters
    }

    private func connect() {
        guard !stopped else { return }
        for candidate in candidates where !trying.values.contains(candidate) {
            trying[start(NWConnection(to: candidate, using: Self.parameters))] = candidate
        }
    }

    private func start(_ connection: NWConnection) -> UInt64 {
        lastNumber += 1
        let number = lastNumber
        connections[number] = connection
        connection.stateUpdateHandler = { [weak self] state in
            MainActor.assumeIsolated {
                switch state {
                case .ready:
                    self?.handle(.opened(number))
                    self?.receive(from: connection, number)
                    self?.expectAnswer(on: number)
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

    private func receive(from connection: NWConnection, _ number: UInt64) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 1 << 16) { [weak self] data, _, isComplete, error in
            MainActor.assumeIsolated {
                guard let self, self.connections[number] != nil else { return }
                if let data, !data.isEmpty {
                    self.answered.insert(number)
                    self.handle(.received(number, data))
                }
                if isComplete || error != nil {
                    self.lost(number)
                } else {
                    self.receive(from: connection, number)
                }
            }
        }
    }

    /// Something else may be at an old address. If it says nothing, try the others.
    private func expectAnswer(on number: UInt64) {
        guard trying[number] != nil else { return }
        after(.seconds(5)) { link in
            if !link.answered.contains(number) { link.lost(number) }
        }
    }

    private func lost(_ number: UInt64) {
        guard let connection = connections.removeValue(forKey: number) else { return }
        connection.stateUpdateHandler = nil
        connection.cancel()
        handle(.closed(number))
        after(.milliseconds(500)) { link in
            link.trying[number] = nil
            link.connect()
        }
    }

    private func after(_ time: Duration, _ act: @escaping @MainActor (PairingLink) -> Void) {
        Task { [weak self] in
            try? await Task.sleep(for: time)
            if let self, !self.stopped { act(self) }
        }
    }

    private func check(_ error: NWError) {
        if case .dns(let code) = error, code == kDNSServiceErr_PolicyDenied { handle(.notAllowed) }
    }
}

/// The Wi-Fi and wired networks this device is directly attached to.
func attachedNetworks() -> [AttachedNetwork] {
    var first: UnsafeMutablePointer<ifaddrs>?
    guard getifaddrs(&first) == 0 else { return [] }
    defer { freeifaddrs(first) }
    return sequence(first: first) { $0?.pointee.ifa_next }.compactMap { item in
        guard let item = item?.pointee, let address = item.ifa_addr, let mask = item.ifa_netmask else { return nil }
        // VPNs and cellular are point to point. The others here are Apple's own device-to-device links.
        let flags = Int32(item.ifa_flags)
        guard flags & IFF_UP != 0, flags & IFF_BROADCAST != 0, flags & (IFF_LOOPBACK | IFF_POINTOPOINT) == 0 else { return nil }
        let interface = String(cString: item.ifa_name)
        guard !["awdl", "llw", "ap"].contains(where: interface.hasPrefix) else { return nil }
        switch Int32(address.pointee.sa_family) {
        case AF_INET:
            let ip = address.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { withUnsafeBytes(of: $0.pointee.sin_addr) { Data($0) } }
            let bits = mask.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { $0.pointee.sin_addr.s_addr.nonzeroBitCount }
            return IPv4Address(ip).map { AttachedNetwork(ip: "\($0)", prefix: UInt8(bits)) }
        case AF_INET6:
            let ip = address.withMemoryRebound(to: sockaddr_in6.self, capacity: 1) { withUnsafeBytes(of: $0.pointee.sin6_addr) { Data($0) } }
            let bits = mask.withMemoryRebound(to: sockaddr_in6.self, capacity: 1) {
                withUnsafeBytes(of: $0.pointee.sin6_addr) { $0.reduce(0) { $0 + $1.nonzeroBitCount } }
            }
            // Link-local addresses mean nothing without the interface, and Bonjour covers them.
            guard let address = IPv6Address(ip), !address.isLinkLocal else { return nil }
            return AttachedNetwork(ip: "\(address)", prefix: UInt8(bits))
        default: return nil
        }
    }
    // IPv4 first: a QR code has room for two.
    .sorted { $0.ip.contains(".") && !$1.ip.contains(".") }
}
