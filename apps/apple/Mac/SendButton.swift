import SwiftUI

/// "Send": picks files and folders, then opens "Send to".
struct SendButton: View {
    let identity: Identity
    /// Already chosen in "Send to", if the owner started from it.
    var receiver: Receiver?
    var title = "Send"
    var isMain = true
    /// Files were chosen, and "Send to" opens in the main window.
    var chosen: () -> Void = {}
    @Environment(AppModel.self) private var model
    @Environment(ToSend.self) private var toSend
    @State private var isChoosing = false

    var body: some View {
        Button(title) { isChoosing = true }
            .buttonStyle(isMain ? .boundMain : .boundSoft)
            .disabled(model.isInConflict)
            .fileImporter(isPresented: $isChoosing, allowedContentTypes: [.item, .folder], allowsMultipleSelection: true) { result in
                guard case .success(let files) = result else { return }
                chosen()
                Task { await toSend.add(files, for: receiver) }
            }
    }
}
