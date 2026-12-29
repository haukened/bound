import SwiftUI

/// The screens for settling a conflict. `DeviceNavigation` closes them once it's settled, here or on
/// another device.
enum ConflictStep: Hashable {
    case choose(Conflict)
    case confirm(keepingThis: Bool)

    @MainActor @ViewBuilder var screen: some View {
        switch self {
        case .choose(let conflict): ConflictView(conflict: conflict)
        case .confirm(let keepsThis): ConflictKeyView(keepsThis: keepsThis)
        }
    }
}

/// Leads to the choice between two versions of the device list, if there are two.
struct ConflictCard: View {
    let identity: Identity

    var body: some View {
        if let conflict = identity.conflict() {
            Card {
                NavigationLink(value: ConflictStep.choose(conflict)) {
                    Row(title: "Sending paused", detail: "Devices changed twice") { Chevron() }
                }
                .buttonStyle(.plain)
            }
        }
    }
}

/// Two devices made changes while apart. The owner chooses which to keep.
private struct ConflictView: View {
    let conflict: Conflict
    @Environment(AppModel.self) private var model
    @State private var keepsThis: Bool?
    @State private var asking = false

    init(conflict: Conflict) {
        self.conflict = conflict
        // With only one to choose from, there's nothing to tap.
        if conflict.thisDevice.canKeep != conflict.other.canKeep { _keepsThis = State(initialValue: conflict.thisDevice.canKeep) }
    }

    private var canChoose: Bool { conflict.thisDevice.canKeep || conflict.other.canKeep }

    var body: some View {
        Screen("Sending paused, devices changed twice") {
            Text("If you didn't make both changes, someone else may have one of your devices.")
                .foregroundStyle(Color.boundTextSecondary)
            version(conflict.thisDevice, isThis: true)
            version(conflict.other, isThis: false)
            if !canChoose {
                Text("Both were confirmed with your recovery key. Set up one of these devices again.")
            } else if !(conflict.thisDevice.canKeep && conflict.other.canKeep) {
                Text("Only the version with the newest recovery key can be kept.")
            }
        } buttons: {
            if canChoose {
                NavigationLink("Keep this one", value: ConflictStep.confirm(keepingThis: keepsThis ?? true))
                    .buttonStyle(.boundMain)
                    .disabled(keepsThis == nil)
            } else {
                Button("Set up again") { asking = true }.buttonStyle(.boundRemove).disabled(model.busy)
            }
        }
        .alert("Set up this \(deviceKind) again?", isPresented: $asking) {
            Button("Cancel", role: .cancel) {}
            Button("Set up again", role: .destructive) { Task { await model.leave() } }
        } message: {
            Text("Remove it on your other device, then add it again.")
        }
    }

    private func version(_ version: ListVersion, isThis: Bool) -> some View {
        Button {
            keepsThis = isThis
        } label: {
            HStack(spacing: 0) {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(version.changes.enumerated()), id: \.offset) { _, change in
                        Row(title: change.title, detail: change.origin) {}
                    }
                }
                if version.canKeep { SelectionMark(selected: keepsThis == isThis).padding(.trailing, Space.medium) }
            }
            .background(Color.boundCard, in: .rect(cornerRadius: Space.corner))
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .disabled(!version.canKeep)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(keepsThis == isThis ? .isSelected : [])
    }
}

/// Confirms the choice with the recovery key.
private struct ConflictKeyView: View {
    let keepsThis: Bool
    @Environment(AppModel.self) private var model
    @State private var words = ""
    @State private var wrong = false

    var body: some View {
        Screen("Enter your 24 words") {
            RecoveryKeyField(label: "Recovery key", words: $words, wrong: $wrong)
        } buttons: {
            Button("Continue") {
                Task { wrong = !(await model.settle(keepingThis: keepsThis, words: words)) }
            }
            .buttonStyle(.boundMain)
            .disabled(!RecoveryKeyField.isComplete(words) || model.busy)
        }
        .modifier(HiddenInAppSwitcher())
    }
}

private extension ListChange {
    var title: String {
        switch kind {
        case .added: "Added \(device ?? "a device")"
        case .removed: "Removed \(device ?? "a device")"
        case .policyChanged: "Limited \(device ?? "a device")"
        case .recoveryKeyReplaced: "Replaced recovery key"
        case .relayChanged: "Changed relay"
        }
    }

    /// Where and when it was made.
    var origin: String {
        let date = Date(timeIntervalSince1970: TimeInterval(time))
        let isToday = Calendar.current.isDateInToday(date)
        let when = isToday ? date.formatted(date: .omitted, time: .shortened) : date.formatted(.dateTime.month().day().hour().minute())
        return switch by {
        case .thisDevice: "On this \(deviceKind), \(when)"
        case .other(let name): "On \(name ?? "another device"), \(when)"
        case .recoveryKey: "With recovery key, \(when)"
        }
    }
}
