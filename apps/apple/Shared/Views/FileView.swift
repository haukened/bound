import SwiftUI

/// Opens a file's own screen.
struct FileLink: Hashable { let id: Data }

/// One file, and what can be done about it.
struct FileView: View {
    let id: Data
    let identity: Identity
    /// Set if it's shown by itself, and not in a list's navigation.
    var close: (() -> Void)?
    @Environment(AppModel.self) private var model

    var body: some View {
        if let file = model.files.all.first(where: { $0.key == id }) { screen(of: file) }
    }

    private func screen(of file: TransferInfo) -> some View {
        let name = model.name(of: file)
        let reach = model.reach(of: file)
        return Screen(model.status(of: file)) {
            FilePicture(path: file.thumbnail, kind: file.kind, size: 160)
            VStack(alignment: .leading, spacing: 4) {
                Text(file.name).font(.body.weight(.semibold))
                Text("\(file.isSending ? "To" : "From") \(name)").font(.subheadline).foregroundStyle(Color.boundTextSecondary)
            }
            .accessibilityElement(children: .combine)
            if let part = model.files.part(of: file) {
                VStack(alignment: .leading, spacing: Space.small) {
                    ProgressLine(part: part, label: "Progress")
                    Text("\(Int64(clamping: model.files.moved[file.id] ?? 0).formatted(.byteCount(style: .file))) of \(file.shownSize)")
                        .font(.subheadline).monospacedDigit().foregroundStyle(Color.boundTextSecondary)
                }
            }
            if file.isSending, file.status == .waiting, !file.isSent, let advice = advice(reach, name, file.person) { Text(advice) }
            if receiver(of: file) != nil { Text("Choose the file again. Bound didn't keep a copy.") }
        } buttons: {
            if let close, file.status.isOver || file.isSent || reach != .nearby { Button("Done", action: close).buttonStyle(.boundMain) }
            #if os(iOS)
            if file.isSending, file.status == .waiting, reach == .needsWiFi, CellularRule.usual != .never {
                Button("Send now") { model.relay.goOnNow(file.id) }.buttonStyle(close == nil ? .boundMain : .boundSoft)
            }
            #endif
            if file.isSending, file.status == .waiting {
                Button("Cancel") { Task { await model.files.cancel(file) } }.buttonStyle(.boundSoft)
            }
            if file.isSending, file.canRetry {
                Button("Retry") { Task { await model.files.retry(file) } }.buttonStyle(close == nil ? .boundMain : .boundSoft)
            }
            if let receiver = receiver(of: file) { SendButton(identity: identity, receiver: receiver, title: "Send again") }
        }
        .filesProblem(model.files)
    }

    /// Whom it can be sent to again, if this one is of no use any more.
    private func receiver(of file: TransferInfo) -> Receiver? {
        guard close == nil, file.isSending, file.needsAnother else { return nil }
        if let person = file.person { return model.receivingPeople.first { $0.id == person && $0.status == .ready }.map(Receiver.person) }
        return identity.receivers.first { $0.id == file.device }.map(Receiver.device)
    }

    /// Only where there's something to do.
    private func advice(_ reach: TransferInfo.Reach, _ name: String, _ person: Data?) -> String? {
        switch reach {
        case .away where person != nil && !ShownToPeople.isOn: "Turn on \"Show me to people nearby\" in Settings, then open Bound near each other."
        case .away where person != nil: hasRelay(person) ? "Open Bound near each other." : "\(name) has no relay. Open Bound near each other."
        case .away: "Open Bound on \(name) near this \(deviceKind). It will be sent then."
        case .noWiFi: "Turn on Wi-Fi. It will be sent when \(name) is nearby."
        case .onlyNearby: "The relay is off for one of your devices. Open Bound on \(name) near this \(deviceKind)."
        case .turnedOff: person == nil ? "Change it in \(name), under Devices." : "Change it on another of your devices."
        case .paused: "Open \(name) in People."
        case .tooLarge: "Send it when \(name) is nearby."
        case .needsWiFi, .nearby, .relay, .relayOffline, .relayFull, .removed: nil
        }
    }
}

private extension FileView {
    func hasRelay(_ person: Data?) -> Bool { model.people?.people.first { $0.id == person }?.relay != nil }
}

private extension TransferInfo {
    var canRetry: Bool { status == .failed(problem: .noSpace) }
    /// The encrypted file is gone, or no use to the other device.
    var needsAnother: Bool { status == .expired || status == .failed(problem: .damaged) || status == .failed(problem: .cannotOpen) }
}
