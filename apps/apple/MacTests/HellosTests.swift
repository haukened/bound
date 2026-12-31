import XCTest
@testable import Bound

/// Whom devices connect to when there's nothing to send, in crowds that are too large to build.
final class HellosTests: XCTestCase {
    private struct Device {
        let person: Data
        var name: String
        var hellos = Hellos()
        /// Names that need no more thought, as in `Nearby`.
        var settled: Set<String> = []
        var open = 0
    }
    private struct Connection {
        let from: Int, to: Int, name: String, end: Int
    }

    /// Everybody has added everybody. Every quarter of an hour, all take new names within two minutes.
    private func run(_ count: Int, seconds: Int) -> (made: [Int], mostOpen: Int, met: Int) {
        var random = SystemRandomNumberGenerator()
        func name() -> String { String(format: "%016llx", random.next() as UInt64) }
        var devices = (0..<count).map { Device(person: Data("\($0)".utf8), name: name()) }
        var open: [Connection] = [], made = [Int](repeating: 0, count: seconds / 900 + 1), mostOpen = 0, met: Set<[Int]> = []
        var renames = devices.map { _ in 900 + Int.random(in: 0...120) }
        let start = Date.now
        var lastChange = 0
        for second in 0..<seconds {
            if renames.contains(where: { $0 <= second }) { lastChange = second }
            // Nothing is due any more until the next new name.
            if second - lastChange > 90, open.isEmpty { continue }
            for connection in open where connection.end <= second {
                devices[connection.from].hellos.ended(connection.name, hasMet: true, now: start.addingTimeInterval(Double(second)))
                devices[connection.from].open -= 1
                devices[connection.to].open -= 1
            }
            open.removeAll { $0.end <= second }
            for at in devices.indices where renames[at] <= second { (devices[at].name, renames[at]) = (name(), renames[at] + 900) }
            for from in devices.indices.shuffled() {
                for to in devices.indices.shuffled() where to != from && !devices[from].settled.contains(devices[to].name) {
                    let (name, person) = (devices[to].name, devices[to].person)
                    let now = start.addingTimeInterval(Double(second))
                    let decision = devices[from].hellos.decide(name, of: person, people: count - 1, own: devices[from].name, now: now)
                    if decision == .met { devices[from].settled.insert(name) }
                    guard decision == .connect else { continue }
                    // `NearbyLink` refuses more than 32.
                    guard devices[to].open < 32 else { devices[from].hellos.ended(name, hasMet: false, now: now); continue }
                    if count - 1 <= Hellos.few { devices[from].settled.insert(name) }
                    if let heard = devices[to].hellos.heard(from: devices[from].person, now: now) { devices[to].settled.insert(heard) }
                    // In a crowd they hang up soon, and otherwise after half a minute of silence.
                    open.append(Connection(from: from, to: to, name: name, end: second + (count - 1 > Hellos.few ? 6 : 30)))
                    devices[from].open += 1
                    devices[to].open += 1
                    made[second / 900] += 1
                    lastChange = second
                    met.insert([min(from, to), max(from, to)])
                    mostOpen = max(mostOpen, devices[from].open, devices[to].open)
                }
            }
        }
        return (made, mostOpen, met.count)
    }

    func testAnOfficeWhereEverybodyKnowsEverybody() {
        let (made, mostOpen, met) = run(150, seconds: 2700)
        print("150 people: \(made) connections a quarter, at most \(mostOpen) at once on a device, \(met) pairs met")
        XCTAssertLessThan(mostOpen, 32)
        XCTAssertEqual(met, 150 * 149 / 2, "Everybody still hears the news")
        XCTAssertLessThan(made.reduce(0, +), 150 * 149 * 3 / 4, "Hardly more than one for each pair")
        XCTAssertEqual(made.last, 0, "Then it's quiet, whatever the names")
    }

    func testAFewPeopleConnectOnceForEachName() {
        let (made, mostOpen, met) = run(9, seconds: 900)
        XCTAssertEqual(met, 36)
        XCTAssertEqual(made, [36, 0], "One for each pair")
        XCTAssertLessThanOrEqual(mostOpen, 8)
    }

    func testOnlyOneSideConnects() {
        var hellos = Hellos()
        let (sam, start) = (Data("Sam".utf8), Date.now)
        XCTAssertEqual(hellos.decide("b", of: sam, people: 1, own: "a", now: start), .connect)
        XCTAssertEqual(hellos.decide("a", of: sam, people: 1, own: "b", now: start), .wait)
        XCTAssertEqual(hellos.decide("a", of: sam, people: 1, own: "b", now: start + 2), .wait)
        XCTAssertEqual(hellos.decide("a", of: sam, people: 1, own: "b", now: start + 3), .connect, "The other may not see this device")
        XCTAssertEqual(hellos.decide("a", of: sam, people: 1, own: "b", now: start + 4), .wait)
        XCTAssertEqual(hellos.heard(from: sam, now: start + 4), "a")
        XCTAssertNil(hellos.heard(from: sam, now: start + 4))
        XCTAssertEqual(hellos.decide("a", of: sam, people: 1, own: "b", now: start + 5), .met, "Sam was faster than the name")
        XCTAssertEqual(hellos.decide("a", of: sam, people: 1, own: "b", now: start + 5), .wait)
        XCTAssertEqual(hellos.connectNow("a", to: sam), .connect, "A file doesn't wait")
        XCTAssertTrue(hellos.awaited.isEmpty)
    }

    func testNewsGoToACrowdOneByOne() {
        var hellos = Hellos()
        let people = (0..<20).map { Data("\($0)".utf8) }
        func round(at now: Date = .now) -> [Int] {
            people.indices.filter { hellos.decide("\($0)", of: people[$0], people: 20, own: "", now: now) == .connect }
        }
        for at in people.indices {
            XCTAssertEqual(round(), [at])
            XCTAssertEqual(round(), [], "One at a time")
            hellos.ended("\(at)", hasMet: true, now: .now)
        }
        XCTAssertEqual(round(), [])
        hellos.hasNews()
        XCTAssertEqual(round(), [0])
        hellos.keep { $0 != "0" }
        XCTAssertEqual(round(), [1], "Whoever left doesn't hold up the others")
        for at in 1..<20 {
            hellos.ended("\(at)", hasMet: at != 7, now: .now)
            XCTAssertEqual(round(), at == 19 ? [] : [at + 1])
        }
        XCTAssertEqual(round(at: .now + 61), [7], "Whoever was too busy is tried again")
    }
}
