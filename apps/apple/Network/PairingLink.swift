import Foundation
import Network

private let log = Log("adding")

/// What was seen of other devices, some of which may be showing a code.
struct Surroundings: Sendable {
    /// The names of services for adding a device or a person.
    var names: Set<String> = []
    /// The UUIDs of Bluetooth services, whatever they're for, each as 16 bytes.
    var services: Set<Data> = []
}

/// How `PairingModel` reaches the other device. Tests have one without a network.
@MainActor
protocol PairingCarrier: AnyObject {
    /// Whether neither Wi-Fi nor Bluetooth can work now, because they're off or not allowed.
    var isCutOff: Bool { get }
    /// Looks around for less than a second, before a code is shown.
    func lookAround() async -> Surroundings
    /// Waits for the other device. Uses Bluetooth too if given its service.
    func listen(as name: String, bluetooth service: Data?) throws
    /// Looks for the other device, and keeps connecting to it until stopped. Uses Bluetooth too if
    /// given its service, and then the other device can also find this one.
    func find(at addresses: [PairingAddress], bluetooth service: Data?, isOther: @escaping @MainActor (String) -> Bool)
    /// Says whether the other device is connected and has proved itself, after looking for it. Meanwhile nobody has
    /// to find this one.
    func isConnected(_ isConnected: Bool)
    func send(_ bytes: Data, on number: UInt64)
    /// Closes a connection once everything is sent.
    func close(_ number: UInt64)
    func stop()
}

/// Finds the other device and carries bytes to and from it, over Wi-Fi or a cable and over Bluetooth
/// at once. It understands none of them: `Pairing` decides who is trusted, and which connection to use.
@MainActor
final class PairingLink: PairingCarrier {
    enum Event {
        /// The other device can connect now. Without a port, only Bluetooth is left.
        case listening(port: UInt16?)
        case connection(Connections.Event)
    }

    typealias Make = @MainActor (@escaping (Event) -> Void) -> any PairingCarrier

    /// A place to connect to.
    private enum Place: Hashable {
        case network(NWEndpoint)
        case bluetooth(UUID)
    }

    /// What the log says about a connection.
    private struct Figures {
        let opened = ContinuousClock.now
        /// When bytes last came or went.
        var last = ContinuousClock.now
        var sent = 0
        var received = 0
    }

    private static let service = "_bound-pair._tcp"
    /// Comes before every name in a simulator. Tests run in several at once on one network, and two typed
    /// codes can have the same public digits. The device that a test plays runs in the same simulator.
    private static let mark: String = {
        #if targetEnvironment(simulator)
        String((ProcessInfo.processInfo.environment["SIMULATOR_UDID"] ?? "").prefix(8)) + "-"
        #else
        ""
        #endif
    }()

    private let handle: (Event) -> Void
    private var connections: Connections!
    private var listener: NWListener?
    private var browser: NWBrowser?
    private var bluetooth: BluetoothLink?
    /// Where the other device may be.
    private var candidates: Set<Place> = []
    private var trying: [UInt64: Place] = [:]
    /// How often `Pairing` closed a connection to each.
    private var closings: [Place: Int] = [:]
    /// Connections the other device has answered on.
    private var answered: Set<UInt64> = []
    /// Connections given up because nothing came.
    private var silent: Set<UInt64> = []
    private var figures: [UInt64: Figures] = [:]
    private var isNetworkRefused = false
    private var stopped = false

    init(handle: @escaping (Event) -> Void) {
        self.handle = handle
        connections = Connections { [weak self] in self?.happened($0) }
    }

    var isCutOff: Bool { (bluetooth?.isOff ?? true) && (isNetworkRefused || !mayReachNetwork()) }

    func lookAround() async -> Surroundings {
        var seen = Surroundings()
        let browser = NWBrowser(for: .bonjour(type: Self.service, domain: nil), using: Connections.parameters)
        browser.stateUpdateHandler = { [weak self] state in
            MainActor.assumeIsolated { if case .waiting(let error) = state { self?.connections.check(error) } }
        }
        browser.browseResultsChangedHandler = { results, _ in
            MainActor.assumeIsolated {
                for case .service(let name, _, _, _) in results.map(\.endpoint) where name.hasPrefix(Self.mark) {
                    seen.names.insert(String(name.dropFirst(Self.mark.count)))
                }
            }
        }
        browser.start(queue: .main)
        let scan = BluetoothScan()
        // With all of it, the code is there within a second.
        let end = ContinuousClock.now + .milliseconds(800)
        while ContinuousClock.now < end, !Task.isCancelled, !(scan.isOff && (isNetworkRefused || !mayReachNetwork())) {
            try? await Task.sleep(for: .milliseconds(50))
        }
        browser.cancel()
        seen.services = scan.stop()
        return seen
    }

    func listen(as name: String, bluetooth service: Data?) throws {
        let listener = try NWListener(using: Connections.parameters)
        listener.service = NWListener.Service(name: Self.mark + name, type: Self.service)
        listener.stateUpdateHandler = { [weak self] state in
            MainActor.assumeIsolated {
                guard let self, !self.stopped else { return }
                switch state {
                case .ready:
                    self.isNetworkRefused = false
                    self.handle(.listening(port: self.listener?.port?.rawValue))
                case .waiting(let error), .failed(let error):
                    self.connections.check(error)
                    self.handle(.listening(port: nil))
                default: break
                }
            }
        }
        listener.newConnectionHandler = { [weak self] connection in
            MainActor.assumeIsolated { _ = self?.connections.start(connection) }
        }
        self.listener = listener
        listener.start(queue: .main)
        bluetooth = service.map(makeBluetooth)
        bluetooth?.listen()
    }

    func find(at addresses: [PairingAddress], bluetooth service: Data?, isOther: @escaping @MainActor (String) -> Bool) {
        for address in addresses {
            if let port = NWEndpoint.Port(rawValue: address.port) {
                candidates.insert(.network(.hostPort(host: NWEndpoint.Host(address.ip), port: port)))
            }
        }
        let browser = NWBrowser(for: .bonjour(type: Self.service, domain: nil), using: Connections.parameters)
        browser.stateUpdateHandler = { [weak self] state in
            MainActor.assumeIsolated {
                switch state {
                case .ready: self?.isNetworkRefused = false
                case .waiting(let error): self?.connections.check(error)
                default: break
                }
            }
        }
        browser.browseResultsChangedHandler = { [weak self] results, _ in
            MainActor.assumeIsolated {
                for case .service(let name, let type, let domain, let interface) in results.map(\.endpoint)
                where name.hasPrefix(Self.mark) && isOther(String(name.dropFirst(Self.mark.count))) {
                    self?.candidates.insert(.network(.service(name: name, type: type, domain: domain, interface: interface)))
                }
                self?.connect()
            }
        }
        self.browser = browser
        browser.start(queue: .main)
        bluetooth = service.map(makeBluetooth)
        bluetooth?.find()
        connect()
    }

    func isConnected(_ isConnected: Bool) { bluetooth?.isConnected = isConnected }

    func send(_ bytes: Data, on number: UInt64) {
        figures[number]?.sent += bytes.count
        figures[number]?.last = .now
        if isBluetooth(number) { bluetooth?.send(bytes, on: number) } else { connections.send(bytes, on: number) }
    }

    func close(_ number: UInt64) {
        logFigures(of: number)
        if isBluetooth(number) { bluetooth?.close(number) } else { connections.close(number) }
        // `Pairing` is done with this connection, but the device may still be the right one.
        guard let place = trying[number] else { return }
        let before = closings[place, default: 0]
        closings[place] = before + 1
        after(min(.milliseconds(500 << min(before, 4)), .seconds(5))) { link in
            link.trying[number] = nil
            link.connect()
        }
    }

    func stop() {
        stopped = true
        figures.keys.forEach(logFigures)
        listener?.cancel()
        browser?.cancel()
        bluetooth?.stop()
        connections.closeAll()
    }

    private func isBluetooth(_ number: UInt64) -> Bool { StreamConnections.isOne(number) }

    private func makeBluetooth(_ service: Data) -> BluetoothLink {
        BluetoothLink(service: service) { [weak self] event in
            guard let self, !self.stopped else { return }
            switch event {
            case .found(let id):
                self.candidates.insert(.bluetooth(id))
                self.connect()
            case .connection(let event): self.happened(event)
            }
        }
    }

    private func connect() {
        guard !stopped else { return }
        for candidate in candidates where !trying.values.contains(candidate) {
            switch candidate {
            case .network(let endpoint): trying[connections.connect(to: endpoint)] = candidate
            case .bluetooth(let id):
                if let number = bluetooth?.connect(to: id) { trying[number] = candidate } else { candidates.remove(candidate) }
            }
        }
    }

    private func happened(_ event: Connections.Event) {
        switch event {
        case .opened(let number):
            figures[number] = Figures()
            expectAnswer(on: number)
        case .received(let number, let bytes):
            figures[number]?.received += bytes.count
            figures[number]?.last = .now
            answered.insert(number)
        case .closed(let number):
            logFigures(of: number)
            // A device that's still there is found again.
            if case .bluetooth = trying[number], let place = trying[number] { candidates.remove(place) }
            let wasSilent = silent.remove(number) != nil
            after(.milliseconds(500)) { link in
                if !wasSilent { link.trying[number] = nil }
                link.connect()
            }
            // Something that answers but says nothing, such as a guest network, mustn't always be first.
            if wasSilent {
                after(.seconds(10)) { link in
                    link.trying[number] = nil
                    link.connect()
                }
            }
        case .notAllowed:
            // Bluetooth may still do.
            isNetworkRefused = true
            return
        }
        handle(.connection(event))
    }

    /// How it went, in bytes and milliseconds, without the time in which nothing came or went at the end.
    private func logFigures(of number: UInt64) {
        guard let one = figures.removeValue(forKey: number) else { return }
        let time = Int((one.last - one.opened) / .milliseconds(1))
        let details = [one.sent, one.received, time].map(LogDetail.number)
        if isBluetooth(number) {
            log.debug("Used Bluetooth: bytes sent, received, ms", details[0], details[1], details[2])
        } else {
            log.debug("Used the network: bytes sent, received, ms", details[0], details[1], details[2])
        }
    }

    /// Something else may be at an old address. If it says nothing, try the others.
    private func expectAnswer(on number: UInt64) {
        // There's little room on Bluetooth, so nobody may keep it by doing nothing.
        guard trying[number] != nil || isBluetooth(number) else { return }
        after(.seconds(trying[number] != nil && isBluetooth(number) ? 10 : 5)) { link in
            guard !link.answered.contains(number) else { return }
            if link.trying[number] != nil { link.silent.insert(number) }
            if link.isBluetooth(number) { link.bluetooth?.lost(number) } else { link.connections.lost(number) }
            link.silent.remove(number)
        }
    }

    private func after(_ time: Duration, _ act: @escaping @MainActor (PairingLink) -> Void) {
        Task { [weak self] in
            try? await Task.sleep(for: time)
            if let self, !self.stopped { act(self) }
        }
    }
}
