import Foundation
import Observation

private let log = Log("pairing")

/// One visit to "Add a device", which may take several attempts.
@MainActor @Observable
final class PairingModel {
    enum Entry { case scan, type, showCode, showDigits }

    enum Stage: Equatable {
        /// Showing or reading a code, as `entry` says.
        case code
        case connecting
        case askToAdd(name: String, inHardware: Bool)
        case askToJoin(name: String)
        case waiting(name: String)
        /// The owner is confirming, or something is being saved.
        case working
        case ended(PairingEnding)
        /// This device can't use the code, or can't reach the other.
        case problem(AppModel.Problem, opensSettings: Bool = false)
    }

    private(set) var stage = Stage.code
    private(set) var entry: Entry
    /// The text of the QR code on screen, and when it last changed.
    private(set) var code: (text: String, since: Date)?
    private(set) var digits: String?
    /// The other device.
    private(set) var name: String?
    let isNew: Bool

    private let party: PairingParty
    private let vault: Vault
    private let finished: () -> Void
    private var pairing: Pairing?
    private var link: PairingLink?
    private var clock: Task<Void, Never>?
    private var port: UInt16?
    private var isListening = false

    init(party: PairingParty, isNew: Bool, vault: Vault, finished: @escaping () -> Void) {
        self.party = party
        self.isNew = isNew
        self.vault = vault
        self.finished = finished
        #if os(iOS)
        entry = .scan
        #else
        entry = .showCode
        #endif
        start(entry)
    }

    /// Starts again with a new session, using or showing this kind of code.
    func start(_ entry: Entry) {
        stop()
        self.entry = entry
        stage = .code
        name = nil
        guard entry == .showCode || entry == .showDigits else { return }
        do {
            let pairing = try entry == .showCode ? Pairing.showCode(party: party) : Pairing.showDigits(party: party)
            let link = begin(pairing)
            if let name = pairing.serviceName() { try link.listen(as: name, bluetooth: pairing.bluetoothService()) }
        } catch {
            fail("Not added", error)
        }
    }

    /// The camera saw a QR code. Returns whether it was one of Bound's.
    func scanned(_ text: String) -> Bool {
        guard stage == .code, entry == .scan else { return true }
        return use { try Pairing.scanned(party: party, text: text) }
    }

    func typed(_ digits: String) {
        guard stage == .code, entry == .type else { return }
        _ = use { try Pairing.typed(party: party, digits: digits) }
    }

    func accept() {
        guard let pairing else { return }
        stage = .working
        run(pairing.accept(now: UInt64(Date.now.timeIntervalSince1970)), of: pairing)
    }

    /// Says no, and leaves nothing behind.
    func cancel() {
        if let pairing { run(pairing.cancel(), of: pairing) }
        stop()
    }

    private func use(_ make: () throws -> Pairing) -> Bool {
        do {
            let pairing = try make()
            let link = begin(pairing)
            stage = .connecting
            link.find(at: pairing.nearbyAddresses(networks: attachedNetworks()), bluetooth: pairing.bluetoothService()) {
                pairing.mayBeOther(serviceName: $0)
            }
            return true
        } catch CodeError.NotBound {
            return false
        } catch CodeError.NewerVersion {
            stage = .problem(.init(title: "Not added, Bound is out of date", detail: "Update Bound on this \(deviceKind)."))
        } catch CodeError.ForPerson {
            stage = .problem(.init(title: "Not added, code is for a person", detail: nil))
        } catch CodeError.BothSetUp {
            stage = .problem(.init(title: "Not added, both already set up", detail: nil))
        } catch CodeError.NeitherSetUp {
            stage = .problem(.init(title: "Not added, neither is set up", detail: "Choose Set up on one of them first."))
        } catch {
            stage = .problem(.init(title: "Not added, code damaged", detail: nil))
        }
        return true
    }

    private func begin(_ pairing: Pairing) -> PairingLink {
        let link = PairingLink { [weak self] event in self?.handle(event, of: pairing) }
        self.pairing = pairing
        self.link = link
        refreshCode()
        clock = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(250))
                guard let self, self.pairing === pairing else { return }
                self.refreshCode()
                self.checkReach()
                self.run(pairing.tick(), of: pairing)
            }
        }
        return link
    }

    private func stop() {
        clock?.cancel()
        link?.stop()
        (pairing, link, clock, port, code, digits) = (nil, nil, nil, nil, nil, nil)
        isListening = false
    }

    /// Either Wi-Fi or Bluetooth is enough, and the owner only hears of it when both are missing.
    private func checkReach() {
        guard stage == .code || stage == .connecting, link?.isCutOff == true else { return }
        log.notice("Wi-Fi and Bluetooth off")
        stop()
        stage = .problem(.init(title: "Not added, Wi-Fi and Bluetooth off", detail: nil), opensSettings: true)
    }

    private func refreshCode() {
        digits = pairing?.digits()
        // The code holds the port, so there's none before this device is listening. With no port, it's
        // for Bluetooth alone.
        guard isListening, let pairing else { return }
        let networks = port == nil ? [] : attachedNetworks()
        let text = pairing.codeText(addresses: networks.map { PairingAddress(ip: $0.ip, port: port ?? 0) })
        if text != code?.text { code = text.map { ($0, .now) } }
    }

    private func handle(_ event: PairingLink.Event, of pairing: Pairing) {
        guard self.pairing === pairing else { return }
        switch event {
        case .listening(let port):
            log.debug("Listening")
            self.port = port
            isListening = true
            refreshCode()
        case .connection(.opened(let connection)):
            log.debug("Connected", .number(Int(connection)))
            run(pairing.opened(connection: connection), of: pairing)
        case .connection(.received(let connection, let bytes)): run(pairing.received(connection: connection, bytes: bytes), of: pairing)
        case .connection(.closed(let connection)): pairing.closed(connection: connection)
        // `checkReach` sees to this.
        case .connection(.notAllowed): break
        }
    }

    private func run(_ steps: [PairingStep], of pairing: Pairing) {
        guard self.pairing === pairing else { return }
        for step in steps {
            switch step {
            case .send(let connection, let bytes): link?.send(bytes, on: connection)
            case .close(let connection): link?.close(connection)
            case .hideCode: stage = .connecting
            case .askToAdd(let name, let inHardware):
                self.name = name
                stage = .askToAdd(name: name, inHardware: inHardware)
            case .askToJoin(let name):
                self.name = name
                stage = .askToJoin(name: name)
            // Only when adding a person, which has no screens yet.
            case .askToAddPerson: break
            case .waitFor(let name):
                self.name = name
                stage = .waiting(name: name)
            case .sign(let bytes): sign(bytes, for: pairing)
            case .save(let secrets): save(secrets, for: pairing)
            case .finished:
                log.debug("Finished")
                finish()
            case .ended(let ending):
                log.notice("Ended", .state(ending))
                stop()
                stage = .ended(ending)
            }
        }
    }

    private func sign(_ bytes: Data, for pairing: Pairing) {
        stage = .working
        Task {
            do {
                let context = try await confirmOwner(isNew ? "add this \(deviceKind)" : "add \(name ?? "a device")")
                run(try pairing.signed(signature: await vault.signChange(bytes, confirmed: context)), of: pairing)
            } catch {
                giveUp(on: pairing, error)
            }
        }
    }

    private func save(_ secrets: [NewSecret], for pairing: Pairing) {
        stage = .working
        Task {
            do {
                run(try await vault.finish(pairing, saving: secrets), of: pairing)
            } catch {
                giveUp(on: pairing, error)
            }
        }
    }

    private func finish() {
        // A new device's last message must still arrive, so its connection closes a little later.
        let link = link
        self.link = nil
        pairing = nil
        clock?.cancel()
        Task {
            try? await Task.sleep(for: .seconds(5))
            link?.stop()
        }
        finished()
    }

    private func giveUp(on pairing: Pairing, _ error: Error) {
        guard self.pairing === pairing else { return }
        run(pairing.cancel(), of: pairing)
        if let error = error as? PresenceError, case .notConfirmed = error { return }
        fail("Not added", error)
    }

    private func fail(_ title: StaticString, _ error: Error) {
        stop()
        stage = .problem(AppModel.problem(title, error, log))
    }
}
