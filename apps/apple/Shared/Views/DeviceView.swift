import SwiftUI

/// One of the owner's other devices.
struct DeviceView: View {
    let device: DeviceInfo
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var asking = false

    var body: some View {
        Screen(device.shownName) {
            Card {
                Row(title: "Added") {
                    Text(Date(timeIntervalSince1970: TimeInterval(device.added)), format: .dateTime.month().day().year())
                        .font(.subheadline)
                        .foregroundStyle(Color.boundTextSecondary)
                }
                .accessibilityElement(children: .combine)
                if !device.inHardware { Row(title: "Software keys") {} }
            }
        } buttons: {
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

/// Lets rows inside open a device's own screen.
struct DeviceNavigation<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        NavigationStack {
            content.navigationDestination(for: DeviceInfo.self) { DeviceView(device: $0) }
        }
    }
}

extension DeviceInfo {
    var shownName: String { name ?? "Unknown device" }
}
