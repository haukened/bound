import SwiftUI

/// One of the owner's other devices.
struct DeviceView: View {
    let device: DeviceInfo
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var asking = false

    private var contact: String? {
        guard !model.nearby.devices.contains(device.id) else { return "Nearby" }
        guard let time = device.lastContact.map({ Date(timeIntervalSince1970: TimeInterval($0)) }) else { return nil }
        return Calendar.current.isDateInToday(time) ? "Today" : time.formatted(.dateTime.month().day().year())
    }

    private var added: Date { Date(timeIntervalSince1970: TimeInterval(device.added)) }

    var body: some View {
        Screen(device.shownName) {
            Card {
                if let contact {
                    Row(title: "Last contact", value: contact) {}.accessibilityElement(children: .combine)
                }
                Row(title: "Added", value: added.formatted(.dateTime.month().day().year())) {}
                    .accessibilityElement(children: .combine)
                if !device.inHardware { Row(title: "Software keys") {} }
            }
        } buttons: {
            #if os(iOS)
            if case .ready(let identity) = model.stage { SendButton(identity: identity, device: device) }
            #endif
            Button("Remove") { asking = true }.buttonStyle(.boundRemove).disabled(model.busy)
        }
        .alert("Remove \(device.shownName)?", isPresented: $asking) {
            Button("Cancel", role: .cancel) {}
            Button("Remove", role: .destructive) {
                Task { if await model.remove(device) { dismiss() } }
            }
        } message: {
            Text("Files it already saved stay on it.")
        }
    }
}

/// Lets rows inside open a device's own screen, or the choice between two versions.
struct DeviceNavigation<Content: View>: View {
    @ViewBuilder let content: Content
    @Environment(AppModel.self) private var model
    @State private var path = NavigationPath()

    var body: some View {
        NavigationStack(path: $path) {
            content
                .navigationDestination(for: DeviceInfo.self) { DeviceView(device: $0) }
                .navigationDestination(for: ConflictStep.self) { $0.screen }
                #if os(iOS)
                .navigationDestination(for: FileLink.self) { link in
                    if case .ready(let identity) = model.stage { FileView(id: link.id, identity: identity) }
                }
                #endif
        }
        .onChange(of: model.isInConflict) { if !model.isInConflict { path = NavigationPath() } }
    }
}

extension DeviceInfo {
    var shownName: String { name ?? "Unknown device" }
}
