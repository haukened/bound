import SwiftUI

/// Whether Bound updates itself, and what's going on with that.
struct UpdatesCard: View {
    // Tests show the settings without it.
    @Environment(Updates.self) private var updates: Updates?

    var body: some View {
        if let updates {
            Card {
                SwitchRow(title: "Update automatically", isOn: Binding(get: { updates.isAutomatic }, set: updates.setAutomatic))
                Row(title: "Bound \(version(updates.state))", detail: detail(updates.state, isAsked: updates.isAsked)) {
                    switch updates.state {
                    case .idle, .upToDate, .failed: Button("Check for updates", action: updates.check).buttonStyle(.boundSoft).disabled(!updates.canCheck)
                    case .ready where updates.isAsked: EmptyView()
                    case .available, .ready: Button("Update", action: updates.install).buttonStyle(.boundSoft)
                    case .checking, .getting: ProgressView().controlSize(.small)
                    }
                }
            }
        }
    }

    private func version(_ state: Updates.State) -> String {
        switch state {
        case .available(let new), .getting(let new, _), .ready(let new): new
        case .idle, .checking, .upToDate, .failed: Self.installed(Bundle.main.infoDictionary ?? [:])
        }
    }

    /// With the build number in a test version, as those share a version. New ones have it too.
    static func installed(_ info: [String: Any]) -> String {
        let version = info["CFBundleShortVersionString"] as? String ?? ""
        guard info["BoundIsTestVersion"] as? String == "YES", let build = info["CFBundleVersion"] as? String else { return version }
        return "\(version) (\(build))"
    }

    private func detail(_ state: Updates.State, isAsked: Bool) -> String? {
        switch state {
        case .idle: nil
        case .checking: "Checking"
        case .upToDate: "Up to date"
        case .failed(let what): what
        case .available: "New version"
        case .getting(_, let part?): "Downloading, \(part.formatted(.percent.precision(.fractionLength(0))))"
        case .getting(_, nil): "Downloading"
        case .ready: isAsked ? "Installs when your files are done" : "Installs when you close this window"
        }
    }
}
