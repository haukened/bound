import SwiftUI

/// The owner's relay and whether it can be reached, or the way to add one. Needs a
/// `NavigationStack` around it.
struct RelayCard: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let isAdded = model.relay.address != nil
        // The relay is for the day when all devices are lost, and only the key helps then.
        Card {
            if !isAdded, !model.recoveryKeySaved {
                // Not a dimmed button, as the reason has to be readable.
                Row(title: "Add a relay", detail: "Save your recovery key first") {}.accessibilityElement(children: .combine)
            } else {
                NavigationLink {
                    RelayView()
                } label: {
                    Row(title: isAdded ? "Relay" : "Add a relay", value: isAdded ? model.relay.status.text : nil) { Chevron() }
                }
                .buttonStyle(.plain)
            }
        }
    }
}

struct RelayView: View {
    @Environment(AppModel.self) private var model
    @State private var isNew = false
    @State private var asking = false

    var body: some View {
        if let address = model.relay.address {
            if isNew { RelayAdded(address: address) { isNew = false } } else { details(address) }
        } else {
            AddRelayView { code in
                // Before the address appears, so that the right screen follows.
                isNew = true
                isNew = await model.addRelay(code)
            }
        }
    }

    private func details(_ address: String) -> some View {
        Screen("Relay") {
            Card {
                Row(title: "Address", value: address) {}.accessibilityElement(children: .combine)
                Row(title: "Status", value: model.relay.status.text) {}.accessibilityElement(children: .combine)
                if let usage = model.relay.usage {
                    Row(title: "Storage", value: usage.text) {}.accessibilityElement(children: .combine)
                }
            }
            if model.relay.hasPush == false {
                Card { Row(title: "Can't notify this \(deviceKind)", detail: "Open Bound to get your files.") {}.accessibilityElement(children: .combine) }
            }
            if let help { Text(help) }
            if let people { Text(people) }
        } buttons: {
            if canChange { Button("Remove") { asking = true }.buttonStyle(.boundRemove).disabled(model.busy) }
        }
        .task(id: model.relay.status) { if model.relay.status == .online { model.relay.askUsage() } }
        .alert("Remove \(address)?", isPresented: $asking) {
            Button("Cancel", role: .cancel) {}
            Button("Remove", role: .destructive) { Task { await model.removeRelay() } }
        } message: {
            Text([waiting, "Your devices can then send only when they're near each other."].compactMap(\.self).joined(separator: " "))
        }
    }

    private var canChange: Bool { if case .ready(let identity) = model.stage { identity.canChangeDevices() } else { false } }

    /// What this device knows to be still at the relay. Those files stay here, and go directly later.
    private var waiting: String? {
        switch model.files.all.count(where: { $0.isSent && $0.person == nil }) {
        case 0: nil
        case 1: "A file you sent hasn't arrived yet."
        case let count: "\(count) files you sent haven't arrived yet."
        }
    }

    private var people: String? {
        switch model.relay.people {
        case .welcome: nil
        case .turnedOff: "This relay only takes files from your own devices"
        }
    }

    private var help: String? {
        switch model.relay.status {
        case .refused: "Remove the relay, then add it again with a new code."
        case .unknown: "If you deleted your identity on another device, delete it here too. If not, remove the relay, then add it again with a new code."
        case .turnedOff: "Another of your devices turned it off for this \(deviceKind)."
        case .wrongTime: "Check the date and time on this \(deviceKind)."
        case .tooOld: "Update your relay. Then remove it here, and add it again with a new code."
        default: nil
        }
    }
}

/// Offers to add a relay as the last step of setting up.
struct OfferRelayView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        // Another device can add one meanwhile, and that's as good.
        if let address = model.relay.address {
            RelayAdded(address: address) { model.finishSetup() }
        } else {
            AddRelayView(skip: { model.finishSetup() }) { _ = await model.addRelay($0) }
        }
    }
}

private struct RelayAdded: View {
    let address: String
    let done: () -> Void
    @Environment(AppModel.self) private var model

    var body: some View {
        Screen("Relay added", subtitle: address) {
            Text("If you lose all your devices, you need this address and your recovery key.")
        } buttons: {
            Button("Done") { done() }.buttonStyle(.boundMain).keyboardShortcut(.defaultAction)
            Button("Print") {
                if case .ready(let identity) = model.stage { printRelaySheet(address: address, identityID: identity.id()) }
            }
            .buttonStyle(.boundSoft)
        }
    }
}

/// From the relay's code to using it.
private struct AddRelayView: View {
    /// Goes on without a relay, during setup.
    var skip: (() -> Void)?
    let add: (RelayCode) async -> Void

    fileprivate enum Step {
        case scan, type
        case confirm(RelayCode)
        /// The code isn't one for a relay.
        case wrong(String)
    }

    @Environment(AppModel.self) private var model
    @State private var step = Step.first
    @State private var text = ""
    @State private var problem: String?

    var body: some View {
        switch step {
        case .scan:
            #if os(iOS)
            ScanView(title: "Add a relay", place: "that your relay shows", found: scanned, enterCode: { step = .type }) { skipButton }
            #else
            EmptyView()
            #endif
        case .type:
            Screen(Step.first.isType ? "Add a relay" : "Enter code") {
                Field(label: "Code from your relay", text: $text, problem: problem, lines: 4)
                    .autocorrectionDisabled()
                    #if os(iOS)
                    .textInputAutocapitalization(.characters)
                    #endif
            } buttons: {
                Button("Continue") { typed() }.buttonStyle(.boundMain).disabled(clean.isEmpty).keyboardShortcut(.defaultAction)
                skipButton
            }
            .onChange(of: text) { problem = nil }
        case .confirm(let code):
            Screen("Use \(code.name())?", subtitle: "It keeps files until your devices get them. It can't read them.") {} buttons: {
                Button("Use") { Task { await add(code) } }
                    .buttonStyle(.boundMain)
                    .keyboardShortcut(.defaultAction)
                Button("Cancel") { startAgain() }.buttonStyle(.boundSoft).keyboardShortcut(.cancelAction)
            }
            .disabled(model.busy)
        case .wrong(let problem):
            Screen(problem) {} buttons: {
                Button("Start again") { startAgain() }.buttonStyle(.boundMain).keyboardShortcut(.defaultAction)
            }
        }
    }

    @ViewBuilder private var skipButton: some View {
        if let skip { Button("Skip") { skip() }.buttonStyle(.boundSoft) }
    }

    /// Terminals break long lines, and copying keeps the breaks.
    private var clean: String { text.components(separatedBy: .newlines).joined().trimmingCharacters(in: .whitespaces) }

    private func startAgain() { (step, text, problem) = (.first, "", nil) }

    private func typed() {
        do {
            step = .confirm(try RelayCode.read(text: clean))
        } catch {
            problem = Self.problem(error)
        }
    }

    private func scanned(_ text: String) -> Bool {
        do {
            step = .confirm(try RelayCode.read(text: text))
        } catch RelayCodeError.NotBound {
            return false
        } catch {
            step = .wrong(Self.problem(error))
        }
        return true
    }

    private static func problem(_ error: Error) -> String {
        switch error {
        case RelayCodeError.ForPairing: "This code isn't for a relay"
        case RelayCodeError.NewerVersion: "Update Bound to use this code"
        case RelayCodeError.OlderVersion: "Update your relay, then get a new code from it"
        case RelayCodeError.Damaged: "This code is incomplete"
        default: "Not a code from a relay"
        }
    }
}

private extension AddRelayView.Step {
    #if os(iOS)
    static var first: Self { .scan }
    #else
    static var first: Self { .type }
    #endif

    var isType: Bool { if case .type = self { true } else { false } }
}

private extension RelayLink.Status {
    var text: String {
        switch self {
        case .connecting: "Connecting"
        case .online: "Online"
        case .offline: "Offline"
        case .refused: "Not allowed"
        case .unknown: "Doesn't know you"
        case .wrongTime: "Clock is wrong"
        case .tooOld: "Too old"
        case .turnedOff: "Turned off"
        }
    }
}

private extension RelayLink.Usage {
    /// Such as "1.2 of 20 GB".
    var text: String {
        let (used, allowed) = (used.formatted(.byteCount(style: .decimal)), allowed.formatted(.byteCount(style: .decimal)))
        if self.used == 0 { return "0 of \(allowed)" }
        let parts = used.split(whereSeparator: \.isWhitespace)
        guard parts.count == 2, parts[1] == allowed.split(whereSeparator: \.isWhitespace).last else { return "\(used) of \(allowed)" }
        return "\(parts[0]) of \(allowed)"
    }
}
