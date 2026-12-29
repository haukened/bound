import SwiftUI

/// "Send": picks files, then opens "Send to".
struct SendButton: View {
    let identity: Identity
    /// Already chosen in "Send to", if the owner started from it.
    var device: DeviceInfo?
    var title = "Send"
    @Environment(AppModel.self) private var model
    @Environment(ToSend.self) private var toSend
    @State private var isChoosing = false

    var body: some View {
        Button(title) { isChoosing = true }
            .buttonStyle(.boundMain)
            .disabled(model.isInConflict)
            .fileImporter(isPresented: $isChoosing, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
                if case .success(let files) = result { Task { await toSend.add(files, for: device) } }
            }
    }
}
