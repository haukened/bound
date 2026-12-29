/// The iPhone only sends in version 0.1.
struct NoInbox: Inbox {
    var canReceive: Bool { false }
    var savesAutomatically: Bool { false }
    func place(_ file: ArrivedFile) throws { throw BoundError.Unavailable }
    func forgetPlaces() {}
}

let deviceInbox = NoInbox()
