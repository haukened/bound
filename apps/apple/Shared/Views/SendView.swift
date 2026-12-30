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
    /// None could go. The files are gone, so they have to be picked again.
    @State private var hasFailed = false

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
                        Row(title: device.shownName, detail: model.nearby.devices.contains(device.id) ? "Nearby" : nil, symbol: device.symbol) {
                            SelectionMark(selected: isChosen)
                        }
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(isChosen ? .isSelected : [])
                }
            }
            Card { LifetimeRow(title: "Expires", lifetime: $lifetime) }
        } buttons: {
            Button("Send") { send() }.buttonStyle(.boundMain).keyboardShortcut(.defaultAction).disabled(chosen == nil || isUsed)
            Button("Cancel", action: close).buttonStyle(.boundSoft).keyboardShortcut(.cancelAction).disabled(isUsed && !hasFailed)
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
            (sent, hasFailed) = (done, done.isEmpty)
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
