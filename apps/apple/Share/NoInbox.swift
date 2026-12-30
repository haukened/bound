/// The share sheet only sends. What waits for this iPhone is left to the app: it isn't opened, claimed
/// or answered here, and its keys stay.
struct NoInbox: Inbox {
    var canReceive: Bool { false }
    var savesAutomatically: Bool { false }
    func place(_ file: ArrivedFile) throws { throw BoundError.Unavailable }
    func forgetPlaces() {}
}

let deviceInbox = NoInbox()
