import Foundation
@testable import Bound

/// Joins devices in one process, so that tests need no network, and no permission to use it.
@MainActor
final class MemoryNetwork {
    fileprivate var links: [String: MemoryLink] = [:]
    fileprivate var lastNumber: UInt64 = 0
    /// Loses what a device sends next, and soon breaks that connection. Then it's `false` again.
    var breaksNext = false
    /// How long everything on a connection takes. Names are always known at once.
    var delay: Duration = .zero
    /// Everything that was ever advertised, oldest first.
    fileprivate(set) var advertised: [AdvertisedName] = []
    /// How many connections there ever were.
    var made: UInt64 { lastNumber }
    /// What devices of strangers advertise.
    var strangers: [String: [Data]] = [:] { didSet { tellNames() } }
    /// Shows new tags for somebody else each time, as if every device had very many people.
    var showsOthers = false { didSet { tellNames() } }
    var connections: Int { links.values.map(\.others.count).reduce(0, +) / 2 }

    /// Breaks every connection. New ones can be made.
    func breakAll() {
        for link in links.values { for number in link.others.keys { link.lose(number) } }
    }

    func makeLink(handle: @escaping (NearbyLink.Event) -> Void) -> any Link { MemoryLink(self, handle) }

    fileprivate func tellNames() {
        let others = (0..<4).map { _ in Data((0..<240).map { _ in .random(in: 0...255) }) }
        let names = links.mapValues { showsOthers ? others : $0.name?.tags ?? [] }.merging(strangers) { own, _ in own }
        for link in links.values { link.tell(.names(names)) }
    }
}

@MainActor
private final class MemoryLink: Link {
    private let network: MemoryNetwork
    private let handle: (NearbyLink.Event) -> Void
    fileprivate private(set) var name: AdvertisedName?
    fileprivate var others: [UInt64: MemoryLink] = [:]

    init(_ network: MemoryNetwork, _ handle: @escaping (NearbyLink.Event) -> Void) { (self.network, self.handle) = (network, handle) }

    /// Later, but in order, as a network would.
    func tell(_ event: NearbyLink.Event) {
        if case .connection = event, network.delay > .zero {
            let time = DispatchTime.now() + .milliseconds(Int(network.delay / .milliseconds(1)))
            return DispatchQueue.main.asyncAfter(deadline: time) { MainActor.assumeIsolated { self.handle(event) } }
        }
        DispatchQueue.main.async { MainActor.assumeIsolated { self.handle(event) } }
    }

    func start(as name: AdvertisedName) { rename(to: name) }

    func rename(to name: AdvertisedName) {
        if let old = self.name { network.links[old.name] = nil }
        self.name = name
        network.links[name.name] = self
        network.advertised.append(name)
        network.tellNames()
    }

    func connect(to name: String) -> UInt64? {
        guard let other = network.links[name] else { return nil }
        network.lastNumber += 1
        let number = network.lastNumber
        (others[number], other.others[number]) = (other, self)
        tell(.connection(.opened(number)))
        other.tell(.connection(.opened(number)))
        return number
    }

    func send(_ bytes: Data, on number: UInt64) {
        guard let other = others[number] else { return }
        guard network.breaksNext else { return other.tell(.connection(.received(number, bytes))) }
        network.breaksNext = false
        // It takes a moment to notice. By then, the device has tried its other connections.
        DispatchQueue.main.asyncAfter(deadline: .now() + 1) { MainActor.assumeIsolated { self.lose(number) } }
    }
    func whenSent(on number: UInt64, _ act: @escaping () -> Void) {
        nonisolated(unsafe) let act = act
        DispatchQueue.main.async { act() }
    }
    func hold(_ number: UInt64, _ isHeld: Bool) {}

    func close(_ number: UInt64) {
        guard let other = others.removeValue(forKey: number) else { return }
        other.others[number] = nil
        other.tell(.connection(.closed(number)))
    }

    /// Neither device closed it.
    fileprivate func lose(_ number: UInt64) {
        close(number)
        tell(.connection(.closed(number)))
    }

    func closeAll(except kept: UInt64?) { for number in others.keys where number != kept { close(number) } }

    func stop() {
        closeAll(except: nil)
        if let name { network.links[name.name] = nil }
        network.tellNames()
    }
}

/// Joins devices that add each other in one process, in place of Wi-Fi and Bluetooth.
@MainActor
final class PairingTable {
    fileprivate var listening: [String: TableLink] = [:]
    fileprivate var lastNumber: UInt64 = 0

    func makeLink(handle: @escaping (PairingLink.Event) -> Void) -> any PairingCarrier { TableLink(self, handle) }
}

@MainActor
private final class TableLink: PairingCarrier {
    private let table: PairingTable
    private let handle: (PairingLink.Event) -> Void
    private var name: String?
    private var others: [UInt64: TableLink] = [:]
    let isCutOff = false

    init(_ table: PairingTable, _ handle: @escaping (PairingLink.Event) -> Void) { (self.table, self.handle) = (table, handle) }

    /// Later, but in order, as a network would.
    private func tell(_ event: PairingLink.Event) {
        DispatchQueue.main.async { MainActor.assumeIsolated { self.handle(event) } }
    }

    func lookAround() async -> Surroundings { Surroundings(names: Set(table.listening.keys)) }

    func listen(as name: String, bluetooth service: Data?) {
        self.name = name
        table.listening[name] = self
        tell(.listening(port: nil))
    }

    func find(at addresses: [PairingAddress], bluetooth service: Data?, isOther: @escaping @MainActor (String) -> Bool) {
        for (name, other) in table.listening where isOther(name) {
            table.lastNumber += 1
            let number = table.lastNumber
            (others[number], other.others[number]) = (other, self)
            tell(.connection(.opened(number)))
            other.tell(.connection(.opened(number)))
        }
    }

    func isConnected(_ isConnected: Bool) {}

    func send(_ bytes: Data, on number: UInt64) { others[number]?.tell(.connection(.received(number, bytes))) }

    func close(_ number: UInt64) {
        guard let other = others.removeValue(forKey: number) else { return }
        other.others[number] = nil
        other.tell(.connection(.closed(number)))
    }

    func stop() {
        if let name { table.listening[name] = nil }
        for number in others.keys { close(number) }
    }
}
