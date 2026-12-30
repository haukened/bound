import Foundation

private let log = Log("notice")

/// Notifications open keys, but only the app saves files, and destroys keys.
struct NoticeInbox: Inbox {
    var canReceive: Bool { true }
    var looksAfterKeys: Bool { false }
    var savesAutomatically: Bool { SavesAutomatically.isOn }
    func place(_ file: ArrivedFile) throws { throw BoundError.Unavailable }
    func forgetPlaces() {}
}

/// Asks the relay about the one file that a push is about, and with "Save automatically" has iOS
/// download it. The app does everything else, and can be running at the same time.
@MainActor
struct PushedFile {
    /// `elsewhere` says what another of the owner's devices did with it.
    typealias Tell = (TransferInfo, _ sender: String, _ elsewhere: String?) -> Void

    let transfer: Data
    private let vault = Vault(inbox: NoticeInbox())

    init(transfer: Data) { self.transfer = transfer }

    /// `tell` hears each time that more is known.
    func ask(tell: @escaping Tell) async {
        // The network can take a moment on an iPhone that was asleep.
        for pause in [0, 1, 3, 5] {
            try? await Task.sleep(for: .seconds(pause))
            do {
                guard try await askOnce(tell: tell) else { continue }
            } catch {
                // Such as before the first unlock.
                log.error("Not asked", .error(error))
            }
            return
        }
    }

    /// Returns `false` if there was no answer.
    private func askOnce(tell: @escaping Tell) async throws -> Bool {
        guard let identity = try await vault.open()?.identity, !identity.isRemoved() else { return true }
        let (transfers, signer) = try await (vault.transfers(), vault.signer())
        let show = {
            guard let file = try transfers.received(id: transfer), let sender = try await name(of: file, identity) else { return }
            tell(file, sender, file.shownElsewhere(on: file.elsewhere.map { identity.name(of: $0.device) }))
        }
        let connection = try RelayConnection.open(identity: identity, signer: signer, transfers: transfers)
        defer { connection.close() }
        connection.useSystemDownloads(busyWith: await SystemUploads.shared.transfers().downloads)
        var steps = connection.startWith(transfer: transfer)
        while !steps.isEmpty {
            switch steps.removeFirst() {
            case .ask(let request):
                guard let answer = try? await RelayWeb.shared.send(request) else { return false }
                steps += connection.answered(number: request.number, status: answer.status, body: answer.body)
            case .openFileKey(let key):
                steps += try await vault.openFileKey(key, on: connection)
                try await show()
            case .handOverDownloads(let transfer, let downloads, _, let space):
                // The app says so later, and offers it again.
                if let free = freeSpace(), free < space {
                    steps += connection.noSpaceFor(transfer: transfer)
                } else if let file = try transfers.received(id: transfer) {
                    SystemUploads.shared.handOver(downloads, of: transfer, allowsCellular: CellularRule.allows(transfer, size: file.size))
                }
            case .ended(let problem):
                log.notice("Ended", .state(problem))
                return problem != .offline
            default: break
            }
        }
        try await show()
        return true
    }

    /// Whoever sent it. Nothing for somebody who was removed, as their files aren't shown any more.
    private func name(of file: TransferInfo, _ identity: Identity) async throws -> String? {
        guard let person = file.person else { return identity.name(of: file.device) }
        return try await vault.withPeople { try $0.people(store: $1, signer: $2).people }.first { $0.id == person }?.name
    }
}
