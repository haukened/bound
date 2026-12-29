import SwiftUI

/// "Send to": the file, the owner's other devices, and how long it may take. Then how it goes.
struct SendView: View {
    let file: PickedFile
    let identity: Identity
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var chosen: DeviceInfo?
    @State private var lifetime = Lifetime.week
    @State private var sent: TransferInfo?
    @State private var isUsed = false

    init(file: PickedFile, identity: Identity, first: DeviceInfo?) {
        (self.file, self.identity) = (file, identity)
        let others = identity.devices().filter { !$0.isThisDevice }
        _chosen = State(initialValue: first ?? (others.count == 1 ? others.first : nil))
    }

    var body: some View {
        Group {
            if let sent { FileView(id: sent.key, identity: identity, isSheet: true) } else { choice }
        }
        .presentationBackground(Color.boundBackground)
        .interactiveDismissDisabled(model.files.isPreparing)
        .filesProblem(model.files)
    }

    private var choice: some View {
        Screen("Send to") {
            HStack(spacing: Space.medium) {
                FileThumbnail(file: file)
                VStack(alignment: .leading, spacing: 4) {
                    Text(file.name).font(.body.weight(.semibold))
                    Text(Int64(clamping: file.size), format: .byteCount(style: .file)).font(.subheadline).foregroundStyle(Color.boundTextSecondary)
                }
            }
            .accessibilityElement(children: .combine)
            Card {
                ForEach(identity.devices().filter { !$0.isThisDevice }, id: \.id) { device in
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
            Card {
                Menu {
                    Picker("Expires", selection: $lifetime) {
                        ForEach(Lifetime.allCases, id: \.self) { Text($0.name).tag($0) }
                    }
                } label: {
                    Row(title: "Expires", value: lifetime.name) { Chevron() }
                }
                .buttonStyle(.plain)
            }
        } buttons: {
            Button("Send") { send() }.buttonStyle(.boundMain).disabled(chosen == nil || isUsed)
            Button("Cancel") { dismiss() }.buttonStyle(.boundSoft).disabled(isUsed)
        }
    }

    private func send() {
        guard let chosen, !isUsed else { return }
        isUsed = true
        Task {
            sent = await model.files.send(file, to: chosen, for: lifetime.rawValue)
            // The reason shows first. The file is gone, so it has to be picked again.
            if sent == nil, model.files.problem == nil { dismiss() }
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
private enum Lifetime: TimeInterval, CaseIterable {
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
}

/// One file, and what can be done about it.
struct FileView: View {
    let id: Data
    let identity: Identity
    var isSheet = false
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        if let file = model.files.all.first(where: { $0.key == id }) { screen(of: file) }
    }

    private func screen(of file: TransferInfo) -> some View {
        let device = identity.name(of: file.device)
        let isNearby = model.nearby.devices.contains(file.device)
        let status = file.shownStatus(deviceName: device, isNearby: isNearby)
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
            } else if file.isSending, file.status == .waiting, !isNearby {
                Text("Open Bound on \(device) near this \(deviceKind). It will be sent then.")
            }
        } buttons: {
            if isSheet, file.status.isOver || !isNearby { Button("Done") { dismiss() }.buttonStyle(.boundMain) }
            if file.isSending, file.status == .waiting {
                Button("Cancel") { Task { await model.files.cancel(file) } }.buttonStyle(.boundSoft)
            }
            if file.isSending, file.canRetry {
                Button("Retry") { Task { await model.files.retry(file) } }.buttonStyle(isSheet ? .boundSoft : .boundMain)
            }
        }
        .filesProblem(model.files)
    }
}

private extension TransferInfo {
    var canRetry: Bool { status == .failed(problem: .noSpace) || status == .failed(problem: .damaged) }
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
