import SwiftUI

/// "Send to": the files, the owner's other devices and people, and how long it may take. Then how it goes.
struct SendView: View {
    let files: [PickedFile]
    let identity: Identity
    let close: () -> Void
    @Environment(AppModel.self) private var model
    /// The ID of a device or person.
    @State private var chosen: Data?
    @State private var search = ""
    @State private var lifetime = Lifetime.usual
    @State private var sent: [Data] = []
    @State private var isUsed = false
    /// None could go. The files are gone, so they have to be picked again.
    @State private var hasFailed = false
    /// Whoever the files are for, while none of their devices has left a key here.
    @State private var awaited: Receiver?
    /// From this many people on, there's a search field.
    private static let many = 9

    init(files: [PickedFile], identity: Identity, first: Receiver? = nil, close: @escaping () -> Void) {
        (self.files, self.identity, self.close) = (files, identity, close)
        let others = identity.receivers
        _chosen = State(initialValue: first?.id ?? (others.count == 1 ? others.first?.id : nil))
    }

    /// As it is now, unless nothing can be sent there any more.
    private var receiver: Receiver? {
        if let device = identity.receivers.first(where: { $0.id == chosen }) { return .device(device) }
        return model.receivingPeople.first { $0.id == chosen && $0.status == .ready }.map(Receiver.person)
    }

    var body: some View {
        Group {
            if let awaited { waiting(for: awaited) } else if sent.isEmpty { choice } else if sent.count == 1 { FileView(id: sent[0], identity: identity, close: close) } else { results }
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
            let (devices, people) = (identity.receivers, model.receivingPeople)
            if !devices.isEmpty {
                // With nobody else, there's nothing to tell apart.
                group(people.isEmpty ? nil : "Devices") {
                    Card {
                        ForEach(devices, id: \.id) { device in
                            choiceRow(device.id, device.shownName, model.nearby.devices.contains(device.id) ? "Nearby" : nil, symbol: device.symbol)
                        }
                    }
                }
            }
            if !people.isEmpty {
                let shown = people.filter { search.isEmpty || $0.name.localizedStandardContains(search) || $0.id == chosen }
                group("People") {
                    if people.count >= Self.many { Field(label: "Search", text: $search) }
                    if !shown.isEmpty {
                        Card {
                            ForEach(shown, id: \.id) { person in
                                let detail = person.whyPaused ?? (model.nearby.people.contains(person.id) ? "Nearby" : nil)
                                choiceRow(person.id, person.name, detail, value: model.whenAdded(person), symbol: "person")
                                    .disabled(person.status != .ready)
                            }
                        }
                    }
                    // It can be sent all the same, and waits here.
                    if case .person(let person) = receiver, let warning = model.warning(about: person) { Text(warning) }
                }
            }
            Card { LifetimeRow(title: "Expires", lifetime: $lifetime) }
        } buttons: {
            Button("Send") { send() }.buttonStyle(.boundMain).keyboardShortcut(.defaultAction).disabled(receiver == nil || isUsed)
            Button("Cancel", action: close).buttonStyle(.boundSoft).keyboardShortcut(.cancelAction).disabled(isUsed && !hasFailed)
        }
    }

    private func group<Content: View>(_ title: String?, @ViewBuilder _ content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: Space.small) {
            if let title { Text(title).font(.title3.weight(.semibold)).accessibilityAddTraits(.isHeader) }
            content()
        }
    }

    private func choiceRow(_ id: Data, _ name: String, _ detail: String?, value: String? = nil, symbol: String) -> some View {
        let isChosen = chosen == id
        return Button { chosen = id } label: { Row(title: name, detail: detail, value: value, symbol: symbol) { SelectionMark(selected: isChosen) } }
            .buttonStyle(.plain)
            .accessibilityAddTraits(isChosen ? .isSelected : [])
    }

    /// Nothing can be encrypted yet, so the files themselves have to stay until it can.
    private func waiting(for receiver: Receiver) -> some View {
        Screen("Not sent, waiting for \(receiver.name)'s devices") {
            Text("Open Bound near each other, with its latest version on both. Leave this open until then.")
        } buttons: {
            Button("Cancel", action: close).buttonStyle(.boundSoft).keyboardShortcut(.cancelAction)
        }
        .onChange(of: model.nearby.people) { send(to: receiver) }
        .onChange(of: model.peopleReads) { send(to: receiver) }
    }

    /// Several files at once, each with a status of its own.
    private var results: some View {
        let shown = model.files.all.filter { sent.contains($0.key) }
        let title = if shown.allSatisfy({ $0.status == .delivered }) { "Delivered" } else if shown.allSatisfy({ $0.status == .delivered || $0.isSent }) { "Sent" } else { "Sending" }
        return Screen(title) {
            Card { ForEach(shown, id: \.key) { FileRow(file: $0) {} } }
        } buttons: {
            Button("Done", action: close).buttonStyle(.boundMain)
        }
    }

    private func send() {
        guard let receiver, !isUsed else { return }
        isUsed = true
        send(to: receiver)
    }

    private func send(to receiver: Receiver) {
        guard !model.files.isPreparing else { return }
        Task {
            var done: [Data] = []
            files: for file in files {
                switch await model.files.send(file, to: receiver, for: TimeInterval(lifetime.rawValue)) {
                case .sent(let transfer): done.append(transfer.key)
                case .failed: break files
                case .waitsForKeys:
                    if done.isEmpty { return awaited = receiver }
                    break files
                }
            }
            (sent, hasFailed, awaited) = (done, done.isEmpty, nil)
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
    #if os(iOS)
    nonisolated(unsafe) static let settings = UserDefaults(suiteName: appGroup)
    #else
    nonisolated(unsafe) static let settings: UserDefaults? = FolderInbox.settings
    #endif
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
        #if os(macOS)
        .menuStyle(.button)
        .menuIndicator(.hidden)
        #endif
        .buttonStyle(.plain)
    }
}
