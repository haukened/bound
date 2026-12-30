#if os(iOS)
import SwiftUI

/// A file that another device sends: a question at first, and once it's saved, a way to it.
struct ReceivedView: View {
    let file: TransferInfo
    let identity: Identity
    @Environment(AppModel.self) private var model
    @Environment(\.openURL) private var openURL

    var body: some View {
        let device = identity.name(of: file.device)
        let reach = model.reach(of: file)
        let place = deviceInbox.savedPlace(of: file)
        Screen(file.shownStatus(deviceName: device, reach: reach)) {
            FilePicture(path: file.thumbnail, kind: file.kind, size: 160)
            VStack(alignment: .leading, spacing: 4) {
                Text(file.name).font(.body.weight(.semibold))
                Text("From \(device)").font(.subheadline).foregroundStyle(Color.boundTextSecondary)
            }
            .accessibilityElement(children: .combine)
            if let part = model.files.part(of: file) {
                VStack(alignment: .leading, spacing: Space.small) {
                    ProgressLine(part: part, label: "Progress")
                    Text("\(Int64(clamping: model.files.moved[file.id] ?? 0).formatted(.byteCount(style: .file))) of \(file.shownSize)")
                        .font(.subheadline).monospacedDigit().foregroundStyle(Color.boundTextSecondary)
                }
            }
            if let place { Text(place == .photos ? "Saved in Photos" : "Saved in Files") }
        } buttons: {
            if model.asksOwner(about: file) {
                Button("Save") { Task { await model.files.accept(file) } }.buttonStyle(.boundMain)
                Button("Decline") { Task { await model.files.decline(file) } }.buttonStyle(.boundSoft)
            }
            if file.status == .accepted, reach == .needsWiFi, CellularRule.usual != .never {
                Button("Receive now") { model.relay.receiveNow(file.id) }.buttonStyle(.boundMain)
            }
            if case .files(let saved?) = place {
                ShareLink("Share", item: saved).labelStyle(.titleOnly).buttonStyle(.boundMain)
                Button("Open in Files") { open(saved) }.buttonStyle(.boundSoft)
            }
        }
        .filesProblem(model.files)
    }

    private func open(_ file: URL) {
        if let place = URL(string: "shareddocuments://" + file.path(percentEncoded: true)) { openURL(place) }
    }
}

/// Files that wait for an answer.
struct WaitingList: View {
    let files: [TransferInfo]
    let identity: Identity
    @Environment(AppModel.self) private var model
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        VStack(alignment: .leading, spacing: Space.small) {
            Text("Waiting").font(.title3.weight(.semibold)).accessibilityAddTraits(.isHeader)
            ForEach(files, id: \.key) { file in
                let device = identity.name(of: file.device)
                Card {
                    NavigationLink(value: FileLink(id: file.key)) {
                        FileRow(file: file, deviceName: "", detail: "\(device), \(file.kind.lowercasedUnlessShort), \(file.shownSize)") {}
                    }
                    .buttonStyle(.plain)
                    let layout = textSize.isAccessibilitySize ? AnyLayout(VStackLayout(spacing: Space.small)) : AnyLayout(HStackLayout(spacing: Space.small))
                    layout {
                        Button("Decline") { Task { await model.files.decline(file) } }.accessibilityLabel("Decline \(file.name)")
                        Button("Save") { Task { await model.files.accept(file) } }.accessibilityLabel("Save \(file.name)")
                    }
                    .buttonStyle(.boundSoft)
                    .padding([.horizontal, .bottom], Space.medium)
                }
            }
        }
    }
}
#endif
