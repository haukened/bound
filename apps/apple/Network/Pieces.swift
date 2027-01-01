import Foundation

/// One value of the characteristic that carries a stream over Bluetooth. See "A stream in pieces" in
/// docs/protocol.md.
struct Piece: Equatable {
    enum Kind: UInt8 {
        /// The connecting device's first. Whatever it said before is over.
        case begin
        /// The next bytes.
        case bytes
        /// The sender says nothing more.
        case end
        /// The sender has room for the pieces before this number.
        case room
    }

    /// The longest value that Bluetooth allows. Most connections take less.
    static let longest = 512
    /// What comes before the bytes.
    static let extra = 3

    let kind: Kind
    /// Tells this stream from the one before.
    let stream: UInt8
    /// Counts the pieces with bytes, and the end. After 255 comes 0.
    var number: UInt8 = 0
    var bytes = Data()

    var value: Data { Data([kind.rawValue, stream, number]) + bytes }
}

extension Piece {
    /// Returns `nil` if it's anything else.
    init?(_ value: Data) {
        let start = [UInt8](value.prefix(Self.extra))
        guard start.count == Self.extra, value.count <= Self.longest, let kind = Kind(rawValue: start[0]) else { return nil }
        self.init(kind: kind, stream: start[1], number: start[2], bytes: Data(value.dropFirst(Self.extra)))
        guard bytes.isEmpty == (kind != .bytes), kind != .begin || number == 0 else { return nil }
    }
}

/// A stream in pieces, on either device. Whoever makes it has the radio. A piece that's lost, repeated or out of
/// order ends it, and the session goes on over a new one.
@MainActor
final class PiecePipe {
    enum Event {
        case opened
        case received(Data)
        /// It takes more bytes now.
        case hasSpace
        /// The other side closed it, or it broke.
        case ended
    }

    struct Radio {
        /// How long a value can be now.
        let size: () -> Int
        /// Sends a piece. Returns `false` if none can be taken now. Then `ready` is called later.
        let put: (Piece) -> Bool
        /// The stream is over.
        let closed: (PiecePipe) -> Void
    }

    /// The room for pieces at first. They're 4 KiB at most, which is what strangers get.
    static let firstRoom: UInt8 = 8
    /// The room once more than that has come, and the most that another device can give.
    static let mostRoom: UInt8 = 32

    var handle: ((Event) -> Void)?
    let stream: UInt8
    /// Whether this device connected, so that it begins.
    private let begins: Bool
    private let radio: Radio
    private var isOpen = false
    private var isFinishing = false
    private var isClosed = false
    /// Whether either side said that this is the end.
    private var hasEnded = false
    /// The next piece's number, and the first that the other device has no room for.
    private var sent: UInt8 = 0
    private var allowed = firstRoom
    /// The same for what comes, and how many bytes did.
    private var came: UInt8 = 0
    private var given = firstRoom
    private var count = 0

    init(stream: UInt8, begins: Bool, radio: Radio) {
        (self.stream, self.begins, self.radio) = (stream, begins, radio)
    }

    func open() {
        if !begins { begun() } else if !put(.begin) { cut() }
    }

    /// The other device agreed to the stream.
    func begun() {
        guard !isOpen else { return }
        isOpen = true
        handle?(.opened)
    }

    /// Takes as many of these bytes as there's room for now, and says how many. `nil` if it's broken.
    func write(_ bytes: Data) -> Int? {
        var count = 0
        while count < bytes.count, sent != allowed {
            let size = min(radio.size(), Piece.longest) - Piece.extra
            guard size > 0 else { return nil }
            let next = Data(bytes.dropFirst(count).prefix(size))
            guard put(.bytes, sent, next) else { break }
            sent &+= 1
            count += next.count
        }
        return count
    }

    /// Nothing more will be written.
    func finish() {
        isFinishing = true
        if !hasEnded, put(.end, sent) { hasEnded = true }
    }

    func close() {
        guard !isClosed else { return }
        isClosed = true
        // If this doesn't get through, the other device notices that nothing comes, or that the radio is gone.
        if isOpen, !hasEnded { _ = put(.end, sent) }
        radio.closed(self)
    }

    /// The radio can take another piece.
    func ready() {
        giveRoom()
        if isFinishing { finish() } else if isOpen { handle?(.hasSpace) }
    }

    /// The other device sent this on this stream.
    func arrived(_ piece: Piece) {
        // It can overtake the answer to the beginning.
        begun()
        switch piece.kind {
        case .bytes where piece.number == came && came != given:
            came &+= 1
            count += piece.bytes.count
            handle?(.received(piece.bytes))
            giveRoom()
        case .end where piece.number == came: cut()
        // Always more than before.
        case .room where piece.number &- sent <= Self.mostRoom && piece.number &- sent > allowed &- sent:
            allowed = piece.number
            if !isFinishing { handle?(.hasSpace) }
        default: fail()
        }
    }

    /// Nothing more comes or goes.
    func cut() {
        hasEnded = true
        handle?(.ended)
    }

    /// Something is missing or doesn't belong here.
    func fail() {
        finish()
        cut()
    }

    /// Says so before the other device has to wait. Whatever came is with the core, which closes this if a
    /// stranger sent too much.
    private func giveRoom() {
        let room = count > 4096 ? Self.mostRoom : Self.firstRoom
        let next = came &+ room
        if !isClosed, !hasEnded, next &- given >= room / 4, put(.room, next) { given = next }
    }

    private func put(_ kind: Piece.Kind, _ number: UInt8 = 0, _ bytes: Data = Data()) -> Bool {
        radio.put(Piece(kind: kind, stream: stream, number: number, bytes: bytes))
    }
}

/// The streams that other devices opened to this one, which shows a code. Anyone nearby can write anything.
@MainActor
final class PieceDoor {
    private let size: (UUID) -> Int
    private let put: (Piece, UUID) -> Bool
    private let start: (PiecePipe) -> Bool
    /// At most one for each device. `start` refuses more than there's room for.
    private var pipes: [UUID: PiecePipe] = [:]

    init(size: @escaping (UUID) -> Int, put: @escaping (Piece, UUID) -> Bool, start: @escaping (PiecePipe) -> Bool) {
        (self.size, self.put, self.start) = (size, put, start)
    }

    /// A device wrote this. Returns whether it may.
    func wrote(_ value: Data, offset: Int, by device: UUID) -> Bool {
        // Only long values come in parts, and Bound never sends one.
        guard offset == 0, let piece = Piece(value) else {
            pipes.removeValue(forKey: device)?.fail()
            return false
        }
        if piece.kind == .begin {
            left(device)
            let radio = PiecePipe.Radio(size: { [size] in size(device) }, put: { [put] in put($0, device) }, closed: { [weak self] pipe in
                if self?.pipes[device] === pipe { self?.pipes[device] = nil }
            })
            let pipe = PiecePipe(stream: piece.stream, begins: false, radio: radio)
            pipes[device] = pipe
            if start(pipe) { return true }
            pipes[device] = nil
            return false
        }
        // The stream before may still have something to say.
        if let pipe = pipes[device], pipe.stream == piece.stream { pipe.arrived(piece) }
        return true
    }

    /// This device is gone, or doesn't listen any more.
    func left(_ device: UUID) { pipes.removeValue(forKey: device)?.cut() }

    func allLeft() { for device in pipes.keys { left(device) } }

    /// The radio can take more, for any of them.
    func ready() { for pipe in pipes.values { pipe.ready() } }
}
