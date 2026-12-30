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

    private var identity: Identity? { if case .ready(let identity) = model.stage { identity } else { nil } }
    private var canChange: Bool { identity?.canChangeDevices() ?? false }
    /// As they are now, not as they were when this screen opened.
    private var rules: DeviceRules { identity?.devices().first { $0.id == device.id }?.rules ?? device.rules }

    /// Goes back by itself if the owner doesn't confirm.
    private func rule(_ rule: WritableKeyPath<DeviceRules, Bool>) -> Binding<Bool> {
        Binding(get: { rules[keyPath: rule] }, set: { isOn in
            var changed = rules
            changed[keyPath: rule] = isOn
            Task { await model.limit(device, to: changed) }
        })
    }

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
            Card {
                SwitchRow(title: "Can send", isOn: rule(\.sends))
                SwitchRow(title: "Can receive", isOn: rule(\.receives))
                SwitchRow(title: "Can use a relay", detail: rules.usesRelay ? nil : "Only sends and receives nearby", isOn: rule(\.usesRelay))
            }
            .disabled(!canChange || model.busy)
            if !canChange { Text("This \(deviceKind) has limits, so it can't change your devices. Use another one.") }
        } buttons: {
            if let identity, identity.receivers.contains(where: { $0.id == device.id }) { SendButton(identity: identity, device: device) }
            if canChange { Button("Remove") { asking = true }.buttonStyle(.boundRemove).disabled(model.busy) }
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
                .navigationDestination(for: FileLink.self) { link in
                    if case .ready(let identity) = model.stage {
                        #if os(iOS)
                        if let file = model.files.all.first(where: { $0.key == link.id && !$0.isSending }) {
                            ReceivedView(file: file, identity: identity)
                        } else {
                            FileView(id: link.id, identity: identity)
                        }
                        #else
                        FileView(id: link.id, identity: identity)
                        #endif
                    }
                }
        }
        #if os(macOS)
        .onChange(of: model.files.toShow, initial: true) {
            guard let file = model.files.toShow else { return }
            (path, model.files.toShow) = (NavigationPath([FileLink(id: file)]), nil)
        }
        #endif
        .onChange(of: model.isInConflict) { if !model.isInConflict { path = NavigationPath() } }
    }
}

extension DeviceInfo {
    var shownName: String { name ?? "Unknown device" }

    var symbol: String {
        #if os(iOS)
        isThisDevice ? "iphone" : "laptopcomputer"
        #else
        isThisDevice ? "laptopcomputer" : "iphone"
        #endif
    }
}
