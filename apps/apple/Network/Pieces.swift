import Foundation

/// One value of the characteristic that carries a stream over Bluetooth, for devices that can't open a
/// channel. See "Wi-Fi and Bluetooth" in docs/protocol.md.
enum Piece: Equatable {
    /// The connecting device's first. Whatever it said before is over.
    case begin
    case bytes(Data)
    /// The sender says nothing more.
    case end

    /// The longest value that Bluetooth allows. Most connections take less.
    static let longest = 512
    /// What comes before the bytes: the kind and the stream's number.
    static let extra = 2

    /// The piece and its stream's number, or `nil` if it's anything else.
    static func read(_ value: Data) -> (piece: Piece, stream: UInt8)? {
        guard value.count >= extra, value.count <= longest, let kind = value.first, let stream = value.dropFirst().first else { return nil }
        let bytes = Data(value.dropFirst(extra))
        switch (kind, bytes.isEmpty) {
        case (0, true): return (.begin, stream)
        case (1, false): return (.bytes(bytes), stream)
        case (2, true): return (.end, stream)
        default: return nil
        }
    }

    func value(in stream: UInt8) -> Data {
        switch self {
        case .begin: Data([0, stream])
        case .bytes(let bytes): Data([1, stream]) + bytes
        case .end: Data([2, stream])
        }
    }
}

/// A stream in pieces, on either device. Whoever makes it has the radio.
@MainActor
final class PiecePipe: Pipe {
    struct Radio {
        /// How long a value can be now.
        let size: () -> Int
        /// Sends a value. Returns `false` if none can be taken now. Then `ready` is called later.
        let put: (Data) -> Bool
        /// The stream is over.
        let closed: (PiecePipe) -> Void
    }

    var handle: ((PipeEvent) -> Void)?
    let stream: UInt8
    /// The connecting device begins. It sends one value at a time, and the answer to each calls `ready`.
    private let begins: Bool
    private let radio: Radio
    private var isOpen = false
    private var isBusy = false
    private var isFinishing = false
    private var isClosed = false
    /// Whether either side said that this is the end.
    private var hasEnded = false

    init(stream: UInt8, begins: Bool, radio: Radio) {
        (self.stream, self.begins, self.radio) = (stream, begins, radio)
    }

    func open() {
        if !begins { opened() } else if !put(.begin) { cut() }
    }

    func write(_ bytes: Data) -> Int? {
        var count = 0
        while count < bytes.count {
            let room = min(radio.size(), Piece.longest) - Piece.extra
            guard room > 0 else { return nil }
            let next = bytes.dropFirst(count).prefix(room)
            guard put(.bytes(Data(next))) else { break }
            count += next.count
        }
        return count
    }

    func finish() {
        isFinishing = true
        if !hasEnded, put(.end) { hasEnded = true }
    }

    func close() {
        guard !isClosed else { return }
        isClosed = true
        // If this doesn't get through, the other device notices once it says something or the radio leaves.
        if isOpen, !hasEnded { _ = radio.put(Piece.end.value(in: stream)) }
        radio.closed(self)
    }

    /// The radio can take another value.
    func ready() {
        isBusy = false
        if !isOpen { return opened() }
        if isFinishing { finish() } else { handle?(.hasSpace) }
    }

    /// The other device sent this on this stream.
    func arrived(_ piece: Piece) {
        // Its first bytes can overtake the answer to `begin`.
        if !isOpen { opened() }
        if case .bytes(let bytes) = piece { handle?(.received(bytes)) } else { cut() }
    }

    /// Nothing more comes or goes.
    func cut() {
        hasEnded = true
        handle?(.ended)
    }

    private func opened() {
        isOpen = true
        handle?(.opened)
    }

    private func put(_ piece: Piece) -> Bool {
        guard !isBusy, radio.put(piece.value(in: stream)) else { return false }
        isBusy = begins
        return true
    }
}

/// The streams that other devices opened to this one, which shows a code. Anyone nearby can write anything.
@MainActor
final class PieceDoor {
    private let size: (UUID) -> Int
    private let put: (Data, UUID) -> Bool
    private let start: (PiecePipe) -> Bool
    /// At most one for each device. `start` refuses more than there's room for.
    private var pipes: [UUID: PiecePipe] = [:]

    init(size: @escaping (UUID) -> Int, put: @escaping (Data, UUID) -> Bool, start: @escaping (PiecePipe) -> Bool) {
        (self.size, self.put, self.start) = (size, put, start)
    }

    /// A device wrote this. Returns whether it may.
    func wrote(_ value: Data, offset: Int, by device: UUID) -> Bool {
        // Only long values come in parts, and Bound never sends one.
        guard offset == 0, let (piece, stream) = Piece.read(value) else {
            left(device)
            return false
        }
        if piece == .begin {
            left(device)
            let radio = PiecePipe.Radio(size: { [size] in size(device) }, put: { [put] in put($0, device) }, closed: { [weak self] pipe in
                if self?.pipes[device] === pipe { self?.pipes[device] = nil }
            })
            let pipe = PiecePipe(stream: stream, begins: false, radio: radio)
            pipes[device] = pipe
            if start(pipe) { return true }
            pipes[device] = nil
            return false
        }
        guard let pipe = pipes[device], pipe.stream == stream else { return false }
        pipe.arrived(piece)
        return true
    }

    /// This device is gone, or doesn't listen any more.
    func left(_ device: UUID) { pipes.removeValue(forKey: device)?.cut() }

    func allLeft() { for device in pipes.keys { left(device) } }

    /// The radio can take more, for any of them.
    func ready() { for pipe in pipes.values { pipe.ready() } }
}
