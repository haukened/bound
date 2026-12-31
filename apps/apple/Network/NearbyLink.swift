import Foundation
import Network

/// How `Nearby` reaches other devices. Tests have one without a network.
@MainActor
protocol Link: AnyObject {
    func start(as name: AdvertisedName) throws
    /// Advertises another name from now on.
    func rename(to name: AdvertisedName)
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

/// What a device is called for a while. Its owner's others recognize the name, and people the tags.
struct AdvertisedName {
    let name: String
    /// The entries `0` to `3` of the TXT record, or fewer.
    let tags: [Data]
}

/// Which of its records a name has. One is enough for 240 people. With more, each has its turn.
struct Turns {
    static let last: Duration = .seconds(5)
    /// The core makes no more than this.
    static let most = 5
    private let records: [[Data]]
    private var place = 0
    private var ends: ContinuousClock.Instant

    init(_ records: [[Data]], now: ContinuousClock.Instant) { (self.records, ends) = (records, now + Self.last) }

    var current: [Data] { records.isEmpty ? [] : records[place] }

    /// The next one, if it's time and there is another.
    mutating func next(now: ContinuousClock.Instant) -> [Data]? {
        guard records.count > 1, now >= ends else { return nil }
        (place, ends) = ((place + 1) % records.count, now + Self.last)
        return current
    }
}

/// Advertises this device to its owner's others and to people, and lists the names that others advertise.
@MainActor
final class NearbyLink: Link {
    enum Event {
        /// Every name on the network now with its tags, Bound's or not.
        case names([String: [Data]])
        case connection(Connections.Event)
    }

    private static let service = "_bound._tcp"
    /// More than an owner has devices and people nearby. Further connections are refused.
    private static let mostConnections = 32

    private let handle: (Event) -> Void
    private var connections: Connections!
    private var listener: NWListener?
    private var browser: NWBrowser?
    private var endpoints: [String: NWEndpoint] = [:]

    init(handle: @escaping (Event) -> Void) {
        self.handle = handle
        connections = Connections { [weak self] in self?.handle(.connection($0)) }
    }

    func start(as name: AdvertisedName) throws {
        let listener = try NWListener(using: Connections.parameters)
        listener.service = Self.service(name)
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

        let browser = NWBrowser(for: .bonjourWithTXTRecord(type: Self.service, domain: nil), using: Connections.parameters)
        browser.stateUpdateHandler = { [weak self] state in
            MainActor.assumeIsolated {
                if case .waiting(let error) = state { self?.connections.check(error) }
            }
        }
        browser.browseResultsChangedHandler = { [weak self] results, _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.endpoints = [:]
                var names: [String: [Data]] = [:]
                for result in results {
                    guard case .service(let name, _, _, _) = result.endpoint else { continue }
                    self.endpoints[name] = result.endpoint
                    // The same name can be there once for each network, and the record can come later.
                    let tags = Self.tags(of: result)
                    if names[name]?.isEmpty ?? true { names[name] = tags }
                }
                self.handle(.names(names))
            }
        }
        self.browser = browser
        browser.start(queue: .main)
    }

    func rename(to name: AdvertisedName) {
        listener?.service = Self.service(name)
    }

    private static func service(_ name: AdvertisedName) -> NWListener.Service {
        var record = NWTXTRecord()
        for (key, tags) in name.tags.enumerated() { record.setEntry(.data(tags), for: "\(key)") }
        return NWListener.Service(name: name.name, type: service, txtRecord: record)
    }

    private static func tags(of result: NWBrowser.Result) -> [Data] {
        guard case .bonjour(let record) = result.metadata else { return [] }
        return (0..<4).compactMap { key in
            // Those that happen to be text come as text.
            switch record.getEntry(for: "\(key)") {
            case .data(let tags): tags
            case .string(let text): Data(text.utf8)
            default: nil
            }
        }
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
