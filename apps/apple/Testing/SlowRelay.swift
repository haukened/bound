import Foundation
import Network
import os

/// Stands between the app and the relay. It counts the parts that iOS asks for, and can be slow, break
/// off, change a byte, point elsewhere or be out of reach.
final class SlowRelay: Sendable {
    private struct State {
        var asked: [String] = []
        var passed: [String: Int] = [:]
        var isOff = false
        var bytesPerSecond = 40_000_000.0
        /// What goes wrong with parts whose path ends like this, and how many times.
        var breaksOff: (part: String, times: Int)?
        var damages: (part: String, times: Int)?
        /// What is sent on to another address, which has the same.
        var redirects: String?
        /// How many uploaded parts the relay won't know what to do with.
        var losesUploads = 0
        /// Whether it knows nothing of what Bound asks for, as before v0.5.
        var isOlder = false
        var open: [ObjectIdentifier: [NWConnection]] = [:]
    }
    private let state = OSAllocatedUnfairLock(uncheckedState: State())
    private let queue = DispatchQueue(label: "slow relay")
    private let listener: NWListener
    private let relay: NWEndpoint

    init(to address: String) throws {
        let url = URL(string: address)!
        relay = .hostPort(host: .init(url.host()!), port: .init(integerLiteral: UInt16(url.port!)))
        listener = try NWListener(using: .tcp, on: .any)
        let ready = DispatchSemaphore(value: 0)
        listener.stateUpdateHandler = { if case .ready = $0 { ready.signal() } }
        listener.newConnectionHandler = { [weak self] in self?.carry($0) }
        listener.start(queue: queue)
        ready.wait()
    }

    var address: String { "http://localhost:\(listener.port!.rawValue)" }
    /// The paths of the parts that were asked for since the last time, such as "/v2/transfers/…/parts/1".
    var asked: [String] { state.withLock { $0.asked } }
    /// How many bytes of a part went by.
    func passed(_ part: Int) -> Int { state.withLock { $0.passed.filter { $0.key.hasSuffix("/\(part)") }.values.max() ?? 0 } }

    func startAfresh(breaksOff: Int? = nil, damages: Int? = nil, times: Int = 1, bytesPerSecond: Double = 40_000_000) {
        state.withLock {
            ($0.asked, $0.passed, $0.bytesPerSecond) = ([], [:], bytesPerSecond)
            $0.breaksOff = breaksOff.map { ("/parts/\($0)", times) }
            $0.damages = damages.map { ("/parts/\($0)", times) }
        }
    }

    /// The next download of this part is sent to another address first.
    func redirect(_ part: Int) { state.withLock { $0.redirects = "/parts/\(part)" } }

    /// The next uploaded parts take 12 seconds each and then don't get there.
    func loseUploads(_ count: Int) { state.withLock { $0.losesUploads = count } }
    /// How many of those are still to come.
    var losesUploads: Int { state.withLock { $0.losesUploads } }

    func turn(older: Bool) { state.withLock { $0.isOlder = older } }

    /// What's on its way still arrives, but nothing new can be asked or told. `turn(off:)` ends both.
    func refuseConnections() { state.withLock { $0.isOff = true } }

    func turn(off: Bool) {
        let open = state.withLock { state in
            defer { if off { state.open = [:] } }
            state.isOff = off
            return off ? state.open.values.flatMap { $0 } : []
        }
        for connection in open { connection.cancel() }
    }

    func stop() {
        listener.cancel()
        turn(off: true)
    }

    private func carry(_ device: NWConnection) {
        guard !state.withLock({ $0.isOff }) else { return device.cancel() }
        let relay = NWConnection(to: relay, using: .tcp)
        state.withLock { $0.open[ObjectIdentifier(device)] = [device, relay] }
        let part = OSAllocatedUnfairLock<(path: String, bytes: Int)?>(initialState: nil)
        let redirected = OSAllocatedUnfairLock<String?>(initialState: nil)
        device.start(queue: queue)
        relay.start(queue: queue)
        pass(from: device, to: relay) { [state] data in
            if state.withLock({ $0.isOlder }), let version = data.prefix(200).firstRange(of: Data("/v2/".utf8)) {
                var data = data
                data[version.lowerBound + 2] = UInt8(ascii: "0")
                return (data, 0)
            }
            // These requests have no body, and fit in one packet.
            let line = String(decoding: data.prefix(200), as: UTF8.self).split(separator: "\r\n").first?.split(separator: " ") ?? []
            if line.count == 3, line[0] == "PUT", line[1].contains("/parts/"), let version = data.prefix(200).firstRange(of: Data("/v2/".utf8)) {
                let isLost = state.withLock { state in
                    defer { state.losesUploads = max(0, state.losesUploads - 1) }
                    return state.losesUploads > 0
                }
                if isLost {
                    var data = data
                    data[version.lowerBound + 2] = UInt8(ascii: "0")
                    return (data, 12)
                }
            }
            let path = line.count == 3 && line[0] == "GET" && line[1].contains("/parts/") ? String(line[1]) : nil
            part.withLock { $0 = path.map { ($0, 0) } }
            guard let path else { return (data, 0) }
            let isRedirected = state.withLock { state in
                state.asked.append(path)
                guard let part = state.redirects, path.hasSuffix(part) else { return false }
                state.redirects = nil
                return true
            }
            guard isRedirected, let version = data.prefix(200).firstRange(of: Data("/v2/".utf8)) else { return (data, 0) }
            // The relay answers something short, and the device gets this instead.
            redirected.withLock { $0 = "HTTP/1.1 302 Found\r\nLocation: \(path)?elsewhere\r\nContent-Length: 0\r\n\r\n" }
            var changed = data
            changed[version.lowerBound + 2] = UInt8(ascii: "0")
            return (changed, 0)
        }
        pass(from: relay, to: device) { [state] data in
            let instead = redirected.withLock { answer in
                defer { answer = nil }
                return answer
            }
            if let instead { return (Data(instead.utf8), 0) }
            guard let (path, bytes) = part.withLock({ part in
                part?.bytes += data.count
                return part
            }) else { return (data, 0) }
            return state.withLock { state in
                state.passed[path] = bytes
                if bytes > 1_000_000, let (wrong, times) = state.breaksOff, times > 0, path.hasSuffix(wrong) {
                    state.breaksOff?.times -= 1
                    return (nil, 0)
                }
                var data = data
                // Always the same byte, as the app counts how often each piece of a file was damaged.
                let spot = 1_500_000 - (bytes - data.count)
                if data.indices.contains(data.startIndex + spot), let (wrong, times) = state.damages, times > 0, path.hasSuffix(wrong) {
                    state.damages?.times -= 1
                    data[data.startIndex + spot] ^= 1
                }
                return (data, Double(data.count) / state.bytesPerSecond)
            }
        }
    }

    /// `change` can keep the bytes, which ends the connection, and says how long to wait first.
    private func pass(from: NWConnection, to: NWConnection, _ change: @escaping @Sendable (Data) -> (Data?, TimeInterval)) {
        from.receive(minimumIncompleteLength: 1, maximumLength: 1 << 20) { [weak self, queue] data, _, isOver, error in
            var content: Data?, wait = 0.0
            if let data {
                let (changed, pause) = change(data)
                guard let changed else {
                    from.cancel()
                    return to.cancel()
                }
                (content, wait) = (changed, pause)
            }
            queue.asyncAfter(deadline: .now() + wait) { [content] in
                if let content { to.send(content: content, completion: .idempotent) }
                guard !isOver, error == nil else {
                    to.send(content: nil, contentContext: .finalMessage, isComplete: true, completion: .contentProcessed { _ in from.cancel() })
                    return
                }
                self?.pass(from: from, to: to, change)
            }
        }
    }
}
