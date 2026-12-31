import SwiftUI

/// "Send to": the files and folders, the owner's other devices and people, and how long it may take. Then how it goes.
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
    /// The owner started from a person's own screen.
    private let isForPerson: Bool
    /// From this many people on, there's a search field.
    private static let many = 9

    init(files: [PickedFile], identity: Identity, first: Receiver? = nil, close: @escaping () -> Void) {
        (self.files, self.identity, self.close) = (files, identity, close)
        let others = identity.receivers
        isForPerson = first?.isPerson == true
        // Nobody else gets a folder just because the person can't.
        let isRefused = isForPerson && files.contains { $0.folder != nil }
        _chosen = State(initialValue: isRefused ? nil : first?.id ?? (others.count == 1 ? others.first?.id : nil))
    }

    /// As it is now, unless nothing can be sent there any more.
    private var receiver: Receiver? {
        if chosen == Receiver.anyID { return identity.canSendToAny() ? .any : nil }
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

    private var hasFolder: Bool { files.contains { $0.folder != nil } }

    /// What is sent, in a few words.
    private var content: String {
        let size = Int64(clamping: files.map(\.size).reduce(0, +)).formatted(.byteCount(style: .file))
        guard files.count == 1, let count = files[0].folder?.info().files else { return size }
        return "\(count == 1 ? "1 file" : "\(count.formatted()) files"), \(size)"
    }

    private var onlyOwnDevices: some View { Text("Folders only go to your own devices. Compress it to send it to a person.") }

    private var choice: some View {
        Screen("Send to") {
            HStack(spacing: Space.medium) {
                FileThumbnail(file: files[0])
                VStack(alignment: .leading, spacing: 4) {
                    Text(files.count == 1 ? files[0].name : "\(files.count) \(hasFolder ? "items" : "files")").font(.body.weight(.semibold))
                    Text(content)
                        .font(.subheadline).foregroundStyle(Color.boundTextSecondary)
                }
            }
            .accessibilityElement(children: .combine)
            let leftOut = files.compactMap { $0.folder?.info().leftOut }.reduce(0, +)
            if leftOut > 0 {
                VStack(alignment: .leading, spacing: 4) {
                    Text(leftOut == 1 ? "1 item will be left out" : "\(leftOut.formatted()) items will be left out")
                    Text("Links that lead outside, for example.").font(.subheadline).foregroundStyle(Color.boundTextSecondary)
                }
                .accessibilityElement(children: .combine)
            }
            if hasFolder, isForPerson { onlyOwnDevices }
            let (devices, people) = (identity.receivers, model.receivingPeople)
            if !devices.isEmpty {
                // With nobody else, there's nothing to tell apart.
                group(people.isEmpty ? nil : "Devices") {
                    Card {
                        if identity.canSendToAny() {
                            choiceRow(Receiver.anyID, Receiver.any.name, "Save it on the one you want", symbol: "macbook.and.iphone")
                        }
                        ForEach(devices, id: \.id) { device in
                            choiceRow(device.id, device.shownName, model.nearby.devices.contains(device.id) ? "Nearby" : nil, symbol: device.symbol)
                        }
                    }
                }
            }
            if !people.isEmpty {
                let shown = people.filter { search.isEmpty || $0.name.localizedStandardContains(search) || $0.id == chosen }
                group("People") {
                    if hasFolder, !isForPerson { onlyOwnDevices }
                    if people.count >= Self.many { Field(label: "Search", text: $search) }
                    if !shown.isEmpty {
                        Card {
                            ForEach(shown, id: \.id) { person in
                                let detail = person.whyPaused ?? (model.nearby.people.contains(person.id) ? "Nearby" : nil)
                                choiceRow(person.id, person.name, detail, value: model.whenAdded(person), symbol: "person")
                                    .disabled(person.status != .ready || hasFolder)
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
            FilePicture(path: nil, kind: file.folder != nil ? "Folder" : file.type.conforms(to: .movie) ? "Video" : file.type.conforms(to: .image) ? "Photo" : "File", size: 56)
        }
    }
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
