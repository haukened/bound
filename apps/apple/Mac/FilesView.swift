import SwiftUI

/// The main window: files that wait for an answer, then those on their way, then the others.
struct FilesView: View {
    let identity: Identity
    @Environment(AppModel.self) private var model

    enum Destination: Hashable { case devices, people, settings }

    var body: some View {
        let files = model.files.inOrder
        let hasOthers = identity.devices().contains { !$0.isThisDevice }
        Screen(files.isEmpty ? "No files" : "Files") {
            ConflictCard(identity: identity)
            if !files.isEmpty {
                Card { ForEach(files, id: \.key) { ListedFile(file: $0, identity: identity) } }
            }
            if !model.recoveryKeySaved { RecoveryKeyCard() }
        } buttons: {
            if !hasOthers { AddDeviceButton() } else if !identity.receivers.isEmpty { SendButton(identity: identity) }
        }
        .toolbar {
            ToolbarSpacer(.flexible)
            ToolbarItemGroup {
                NavigationLink(value: Destination.devices) { Label("Devices", systemImage: "macbook.and.iphone") }
                NavigationLink(value: Destination.people) { Label("People", systemImage: "person.2") }
                NavigationLink(value: Destination.settings) { Label("Settings", systemImage: "slider.horizontal.3") }
            }
        }
        .navigationDestination(for: Destination.self) { destination in
            switch destination {
            case .devices: Screen("Devices") { DeviceCards(identity: identity) } buttons: { AddDeviceButton() }
            case .people: PeopleView(identity: identity)
            case .settings: SettingsView()
            }
        }
        .filesProblem(model.files)
    }
}

/// A file, and what can be done with it. One that was sent opens its own screen.
struct ListedFile: View {
    let file: TransferInfo
    let identity: Identity
    /// Brings up the window, if this isn't in it.
    var showWindow: () -> Void = {}
    @Environment(AppModel.self) private var model

    var body: some View {
        let device = identity.name(of: file.device)
        if file.isSending {
            Button {
                model.files.toShow = file.key
                showWindow()
            } label: { FileRow(file: file, deviceName: device) {} }
                .buttonStyle(.plain)
        } else if file.asksOwner {
            FileRow(file: file, deviceName: device, detail: "\(device), \(file.kind.lowercasedUnlessShort), \(file.shownSize)") {
                Button("Decline") { Task { await model.files.decline(file) } }.buttonStyle(.boundSoft)
                Button("Save") { Task { await model.files.accept(file) } }.buttonStyle(.boundSoft)
            }
        } else if file.status == .accepted, deviceInbox.folder == nil {
            FileRow(file: file, deviceName: device, detail: "Not saved, folder missing", isProblem: true) {
                ChooseFolderButton(label: "Choose folder")
            }
        } else if FolderInbox.place(of: file) != nil {
            Button { FolderInbox.showInFinder(file) } label: { FileRow(file: file, deviceName: device) {} }
                .buttonStyle(.plain)
                .help("Show in Finder")
                .accessibilityHint("Shows it in Finder")
        } else {
            FileRow(file: file, deviceName: device) {}
        }
    }
}

extension FilesModel {
    /// Files that need something first, then the others with the newest first.
    var inOrder: [TransferInfo] {
        let isMoving = { (file: TransferInfo) in file.status == .accepted || file.isSending && file.status == .waiting && !file.isSent }
        return all.filter(\.asksOwner) + all.filter(isMoving) + all.filter { !$0.asksOwner && !isMoving($0) }
    }
}

/// What the menu bar item opens: the file that waits, or the latest ones.
struct MenuView: View {
    let model: AppModel
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        VStack(alignment: .leading, spacing: Space.medium) {
            if case .ready(let identity) = model.stage {
                if let file = model.files.waiting.last { question(about: file, from: identity.name(of: file.device)) } else { recent(identity) }
            } else {
                Text("Not set up").font(.headline)
                buttons
            }
        }
        .padding(Space.medium)
        .frame(width: 360)
        .foregroundStyle(Color.boundText)
        .background(Color.boundBackground)
        .environment(model)
    }

    @ViewBuilder private func question(about file: TransferInfo, from device: String) -> some View {
        Text("From \(device)").font(.headline).accessibilityAddTraits(.isHeader)
        Card { FileRow(file: file, deviceName: "") {} }
        HStack(spacing: Space.small) {
            Spacer(minLength: 0)
            Button("Decline") { Task { await model.files.decline(file) } }.buttonStyle(.boundSoft)
            Button("Save") { Task { await model.files.accept(file) } }.buttonStyle(.boundMain)
        }
    }

    @ViewBuilder private func recent(_ identity: Identity) -> some View {
        let files = model.files.inOrder.prefix(3)
        Text(files.isEmpty ? "No files" : "Recent").font(.headline).accessibilityAddTraits(.isHeader)
        if !files.isEmpty { Card { ForEach(files, id: \.key) { ListedFile(file: $0, identity: identity, showWindow: showWindow) } } }
        buttons
    }

    private var buttons: some View {
        HStack(spacing: Space.small) {
            Spacer(minLength: 0)
            Button("Quit") { NSApp.terminate(nil) }.buttonStyle(.boundSoft)
            Button("Open Bound", action: showWindow).buttonStyle(.boundSoft)
        }
    }

    private func showWindow() {
        openWindow(id: "main")
        NSApp.activate()
    }
}
