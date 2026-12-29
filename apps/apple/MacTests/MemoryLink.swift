import Foundation
@testable import Bound

/// Joins devices in one process, so that tests need no network, and no permission to use it.
@MainActor
final class MemoryNetwork {
    fileprivate var links: [String: MemoryLink] = [:]
    fileprivate var lastNumber: UInt64 = 0

    func makeLink(handle: @escaping (NearbyLink.Event) -> Void) -> any Link { MemoryLink(self, handle) }

    fileprivate func tellNames() {
        for link in links.values { link.tell(.names(Set(links.keys))) }
    }
}

@MainActor
private final class MemoryLink: Link {
    private let network: MemoryNetwork
    private let handle: (NearbyLink.Event) -> Void
    private var name: String?
    private var others: [UInt64: MemoryLink] = [:]

    init(_ network: MemoryNetwork, _ handle: @escaping (NearbyLink.Event) -> Void) { (self.network, self.handle) = (network, handle) }

    /// Later, but in order, as a network would.
    func tell(_ event: NearbyLink.Event) {
        DispatchQueue.main.async { MainActor.assumeIsolated { self.handle(event) } }
    }

    func start(as name: String) { rename(to: name) }

    func rename(to name: String) {
        if let old = self.name { network.links[old] = nil }
        self.name = name
        network.links[name] = self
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

    func send(_ bytes: Data, on number: UInt64) { others[number]?.tell(.connection(.received(number, bytes))) }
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

    func closeAll(except kept: UInt64?) { for number in others.keys where number != kept { close(number) } }

    func stop() {
        closeAll(except: nil)
        if let name { network.links[name] = nil }
        network.tellNames()
    }
}
