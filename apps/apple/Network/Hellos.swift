import Foundation

/// Decides which people nearby to connect to when there's no file for them. A connection brings news,
/// such as a new relay, but in a crowd of people who know each other there would be far too many.
///
/// Whoever's near is recognized without one, by the tags. So with more than a few people near, each
/// gets one connection after another, and then none until this device has news.
struct Hellos {
    /// Up to this many people, a device connects at once, and again to every new name.
    static let few = 8
    /// How long the side with the higher name waits for the other to connect.
    static let patience: TimeInterval = 3

    enum Decision: Equatable {
        case connect
        /// The other side connects. If it hasn't by then, ask again.
        case wait
        /// They connected before this device saw the name.
        case met
        /// Not now. They count as nearby all the same.
        case leave
    }

    /// Who got a connection since there were news.
    private var greeted: Set<Data> = []
    /// The names that this device waits for, with who it is and since when.
    private(set) var awaited: [String: (person: Data, since: Date)] = [:]
    /// The one in a crowd who's being connected to.
    private(set) var current: String?
    private var currentPerson: Data?
    /// People who connected and whose name wasn't there yet, and when.
    private var early: [Data: Date] = [:]
    /// When to try somebody in a crowd again who didn't answer, or was too busy.
    private var later: [Data: Date] = [:]
    static let pause: TimeInterval = 60

    /// `people` is how many different ones are near, this one too.
    mutating func decide(_ name: String, of person: Data, people: Int, own: String, now: Date) -> Decision {
        guard people <= Self.few else {
            awaited[name] = nil
            guard current == nil, later[person].map({ $0 <= now }) ?? true, greeted.insert(person).inserted else { return .leave }
            (current, currentPerson) = (name, person)
            return .connect
        }
        // One connection is enough for both sides, so only one makes it.
        let since = awaited[name]?.since ?? now
        if own >= name, let time = early.removeValue(forKey: person), now.timeIntervalSince(time) < Self.patience { return .met }
        guard own < name || now.timeIntervalSince(since) >= Self.patience else {
            awaited[name] = (person, since)
            return .wait
        }
        return connectNow(name, to: person)
    }

    /// There's a file, so nobody waits.
    mutating func connectNow(_ name: String, to person: Data) -> Decision {
        awaited[name] = nil
        greeted.insert(person)
        return .connect
    }

    /// Somebody connected to this device. Returns the name that it needn't connect to any more. With
    /// several devices, it can be another one's, but each of them connects or is waited for.
    mutating func heard(from person: Data, now: Date) -> String? {
        greeted.insert(person)
        guard let name = awaited.first(where: { $0.value.person == person })?.key else {
            early[person] = now
            return nil
        }
        awaited[name] = nil
        return name
    }

    /// The connection to this name is over, or the next person needn't wait for it any more. `hasMet` is
    /// whether the other side proved who it is.
    mutating func ended(_ name: String, hasMet: Bool, now: Date) {
        guard current == name, let person = currentPerson else { return }
        (current, currentPerson) = (nil, nil)
        if !hasMet {
            greeted.remove(person)
            later[person] = now.addingTimeInterval(Self.pause)
        }
    }

    /// Only these names are left on the network.
    mutating func keep(where isThere: (String) -> Bool) {
        awaited = awaited.filter { isThere($0.key) }
        if let name = current, !isThere(name) { (current, currentPerson) = (nil, nil) }
    }

    /// This device has something new to say to everybody.
    mutating func hasNews() { (greeted, later) = ([], [:]) }
}
