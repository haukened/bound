import SwiftUI

/// "Send to": the files, the owner's other devices, and how long it may take. Then how it goes.
struct SendView: View {
    let files: [PickedFile]
    let identity: Identity
    let close: () -> Void
    @Environment(AppModel.self) private var model
    @State private var chosen: DeviceInfo?
    @State private var lifetime = Lifetime.usual
    @State private var sent: [Data] = []
    @State private var isUsed = false

    init(files: [PickedFile], identity: Identity, first: DeviceInfo? = nil, close: @escaping () -> Void) {
        (self.files, self.identity, self.close) = (files, identity, close)
        let others = identity.receivers
        _chosen = State(initialValue: first ?? (others.count == 1 ? others.first : nil))
    }

    var body: some View {
        Group {
            if sent.isEmpty { choice } else if sent.count == 1 { FileView(id: sent[0], identity: identity, close: close) } else { results }
        }
        .presentationBackground(Color.boundBackground)
        .interactiveDismissDisabled(model.files.isPreparing)
        .filesProblem(model.files)
    }

    private var choice: some View {
        Screen("Send to") {
            HStack(spacing: Space.medium) {
                FileThumbnail(file: files[0])
                VStack(alignment: .leading, spacing: 4) {
                    Text(files.count == 1 ? files[0].name : "\(files.count) files").font(.body.weight(.semibold))
                    Text(Int64(clamping: files.map(\.size).reduce(0, +)), format: .byteCount(style: .file))
                        .font(.subheadline).foregroundStyle(Color.boundTextSecondary)
                }
            }
            .accessibilityElement(children: .combine)
            Card {
                ForEach(identity.receivers, id: \.id) { device in
                    let isChosen = chosen?.id == device.id
                    Button { chosen = device } label: {
                        Row(title: device.shownName, detail: model.nearby.devices.contains(device.id) ? "Nearby" : nil, symbol: "laptopcomputer") {
                            SelectionMark(selected: isChosen)
                        }
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(isChosen ? .isSelected : [])
                }
            }
            Card { LifetimeRow(title: "Expires", lifetime: $lifetime) }
        } buttons: {
            Button("Send") { send() }.buttonStyle(.boundMain).disabled(chosen == nil || isUsed)
            Button("Cancel", action: close).buttonStyle(.boundSoft).disabled(isUsed)
        }
    }

    /// Several files at once, each with a status of its own.
    private var results: some View {
        let shown = model.files.all.filter { sent.contains($0.key) }
        let title = if shown.allSatisfy({ $0.status == .delivered }) { "Delivered" } else if shown.allSatisfy({ $0.status == .delivered || $0.isSent }) { "Sent" } else { "Sending" }
        return Screen(title) {
            Card { ForEach(shown, id: \.key) { FileRow(file: $0, deviceName: identity.name(of: $0.device)) {} } }
        } buttons: {
            Button("Done", action: close).buttonStyle(.boundMain)
        }
    }

    private func send() {
        guard let chosen, !isUsed else { return }
        isUsed = true
        Task {
            var done: [Data] = []
            for file in files {
                guard let transfer = await model.files.send(file, to: chosen, for: TimeInterval(lifetime.rawValue)) else { break }
                done.append(transfer.key)
            }
            // If none could go, the reason shows. The files are gone, so they have to be picked again.
            sent = done
        }
    }
}

private struct FileThumbnail: View {
    let file: PickedFile

    var body: some View {
        if let picture = file.thumbnail.flatMap(Image.init(picture:)) {
            picture.resizable().scaledToFill().frame(width: 56, height: 56).clipShape(.rect(cornerRadius: Space.corner)).accessibilityHidden(true)
        } else {
            FilePicture(path: nil, kind: file.type.conforms(to: .movie) ? "Video" : file.type.conforms(to: .image) ? "Photo" : "File", size: 56)
        }
    }
}

/// How long a file may take to arrive.
enum Lifetime: Int, CaseIterable {
    case hour = 3600
    case day = 86400
    case week = 604_800
    case month = 2_592_000

    var name: String {
        switch self {
        case .hour: "1 hour"
        case .day: "1 day"
        case .week: "7 days"
        case .month: "30 days"
        }
    }

    /// Where the owner's usual choice is kept. The share sheet uses it too.
    static let setting = "lifetime" + (profile.map { "-\($0)" } ?? "")
    nonisolated(unsafe) static let settings = UserDefaults(suiteName: appGroup)
    static var usual: Self { (settings?.object(forKey: setting) as? Int).flatMap(Self.init) ?? .week }
}

struct LifetimeRow: View {
    let title: String
    @Binding var lifetime: Lifetime

    var body: some View {
        Menu {
            Picker(title, selection: $lifetime) {
                ForEach(Lifetime.allCases, id: \.self) { Text($0.name).tag($0) }
            }
        } label: {
            Row(title: title, value: lifetime.name) { Chevron() }
        }
        .buttonStyle(.plain)
    }
}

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
        let device = identity.name(of: file.device)
        let reach = model.reach(of: file)
        let status = file.shownStatus(deviceName: device, reach: reach)
        return Screen(status) {
            FilePicture(path: file.thumbnail, kind: file.kind, size: 160)
            VStack(alignment: .leading, spacing: 4) {
                Text(file.name).font(.body.weight(.semibold))
                Text("\(file.isSending ? "To" : "From") \(device)").font(.subheadline).foregroundStyle(Color.boundTextSecondary)
            }
            .accessibilityElement(children: .combine)
            if let part = model.files.part(of: file) {
                VStack(alignment: .leading, spacing: Space.small) {
                    ProgressLine(part: part, label: "Progress")
                    Text("\(Int64(clamping: model.files.moved[file.id] ?? 0).formatted(.byteCount(style: .file))) of \(file.shownSize)")
                        .font(.subheadline).monospacedDigit().foregroundStyle(Color.boundTextSecondary)
                }
            }
            if file.isSending, file.status == .waiting, !file.isSent, let advice = advice(reach, device) { Text(advice) }
            if receiver(of: file) != nil { Text("Choose the file again. Bound didn't keep a copy.") }
        } buttons: {
            if let close, file.status.isOver || file.isSent || reach != .nearby { Button("Done", action: close).buttonStyle(.boundMain) }
            if file.isSending, file.status == .waiting, reach == .needsWiFi, CellularRule.usual != .never {
                Button("Send now") { model.relay.sendNow(file.id) }.buttonStyle(close == nil ? .boundMain : .boundSoft)
            }
            if file.isSending, file.status == .waiting {
                Button("Cancel") { Task { await model.files.cancel(file) } }.buttonStyle(.boundSoft)
            }
            if file.isSending, file.canRetry {
                Button("Retry") { Task { await model.files.retry(file) } }.buttonStyle(close == nil ? .boundMain : .boundSoft)
            }
            if let receiver = receiver(of: file) { SendButton(identity: identity, device: receiver, title: "Send again") }
        }
        .filesProblem(model.files)
    }

    /// Whom it can be sent to again, if this one is of no use any more.
    private func receiver(of file: TransferInfo) -> DeviceInfo? {
        guard close == nil, file.isSending, file.needsAnother else { return nil }
        return identity.receivers.first { $0.id == file.device }
    }

    /// Only where there's something to do.
    private func advice(_ reach: TransferInfo.Reach, _ device: String) -> String? {
        switch reach {
        case .away: "Open Bound on \(device) near this \(deviceKind). It will be sent then."
        case .noWiFi: "Turn on Wi-Fi. It will be sent when \(device) is nearby."
        case .onlyNearby: "The relay is off for one of your devices. Open Bound on \(device) near this \(deviceKind)."
        case .turnedOff: "Change it in \(device), under Devices."
        case .tooLarge: "Send it when \(device) is nearby."
        case .needsWiFi, .nearby, .relay, .relayOffline, .relayFull: nil
        }
    }
}

private extension TransferInfo {
    var canRetry: Bool { status == .failed(problem: .noSpace) }
    /// The encrypted file is gone, or no use to the other device.
    var needsAnother: Bool { status == .expired || status == .failed(problem: .damaged) || status == .failed(problem: .cannotOpen) }
}

/// The files of one day, or the latest ones.
struct FileList: View {
    let title: String
    let files: [TransferInfo]
    let identity: Identity

    var body: some View {
        VStack(alignment: .leading, spacing: Space.small) {
            Text(title).font(.title3.weight(.semibold)).accessibilityAddTraits(.isHeader)
            Card {
                ForEach(files, id: \.key) { file in
                    NavigationLink(value: FileLink(id: file.key)) { FileRow(file: file, deviceName: identity.name(of: file.device)) {} }
                        .buttonStyle(.plain)
                }
            }
        }
    }
}

/// Opens a file's own screen.
struct FileLink: Hashable { let id: Data }

struct HistoryView: View {
    let identity: Identity
    @Environment(AppModel.self) private var model

    var body: some View {
        let days = Dictionary(grouping: model.files.all) { Calendar.current.startOfDay(for: $0.date) }
        Screen(days.isEmpty ? "No files" : "History") {
            ForEach(days.keys.sorted(by: >), id: \.self) { day in
                FileList(title: name(of: day), files: days[day] ?? [], identity: identity)
            }
        } buttons: {}
    }

    private func name(of day: Date) -> String {
        if Calendar.current.isDateInToday(day) { return "Today" }
        if Calendar.current.isDateInYesterday(day) { return "Yesterday" }
        return day.formatted(.dateTime.month().day().year())
    }
}
