import SwiftUI

struct SwitchRow: View {
    let title: String
    var detail: String?
    @Binding var isOn: Bool

    var body: some View {
        Row(title: title, detail: detail) {
            Toggle(title, isOn: $isOn).labelsHidden().toggleStyle(.switch).tint(.boundCobalt)
        }
    }
}

/// Whether people nearby can see this device.
struct ShownToPeopleCard: View {
    @AppStorage(ShownToPeople.setting, store: Lifetime.settings) private var isOn = true
    @Environment(AppModel.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: Space.small) {
            Card { SwitchRow(title: "Show me to people nearby", detail: "On this \(deviceKind)", isOn: $isOn) }
            if !isOn { Text("People can reach you only through your relay.").font(.subheadline).foregroundStyle(Color.boundTextSecondary) }
        }
        .onChange(of: isOn) { Task { await model.load() } }
    }
}

/// Pages to read, which Bound this is, and the log for finding out what's wrong with it. Needs a
/// `NavigationStack` around it.
struct HelpCard: View {
    @State private var isOn = DebugLog.isOn
    @State private var hasLog = DebugLog.file != nil

    var body: some View {
        Card {
            page("Help", "help")
            page("Privacy policy", "privacy")
            NavigationLink {
                LicensesView()
            } label: {
                Row(title: "Licenses") { Chevron() }
            }
            .buttonStyle(.plain)
            SwitchRow(title: "Debug logging", detail: isOn ? "Off after 24 hours" : nil, isOn: Binding(get: { isOn }, set: turn))
            if hasLog {
                NavigationLink {
                    DebugLogView()
                } label: {
                    Row(title: "Share log") { Chevron() }
                }
                .buttonStyle(.plain)
            }
            Row(title: "Version", value: ThisBound.description) {}
                .accessibilityElement(children: .combine)
        }
        .onAppear(perform: look)
    }

    private func page(_ title: String, _ name: String) -> some View {
        SwiftUI.Link(destination: URL(string: "https://github.com/haukened/bound/blob/main/docs/\(name).md")!) {
            Row(title: title) { Image(systemName: "arrow.up.right").foregroundStyle(Color.boundTextSecondary).accessibilityHidden(true) }
        }
        .buttonStyle(.plain)
    }

    private func turn(on: Bool) {
        // If it can't be written, the switch goes back.
        if on { try? DebugLog.start() } else { try? DebugLog.stop() }
        look()
    }

    private func look() { (isOn, hasLog) = (DebugLog.isOn, DebugLog.file != nil) }
}

/// What Bound is made of. `scripts/licenses.py` writes the file.
private struct LicensesView: View {
    private struct License { let names: String, text: String }
    @State private var licenses: [License] = []

    var body: some View {
        Screen("Licenses") {
            Text("Bound is free software under the GNU Affero General Public License 3.0. It comes without any warranty.")
            SwiftUI.Link("Source and license", destination: URL(string: "https://github.com/haukened/bound")!).buttonStyle(.boundSoft)
            Text("It includes these libraries.")
            LazyVStack(alignment: .leading, spacing: Space.group) {
                ForEach(licenses.indices, id: \.self) { place in
                    VStack(alignment: .leading, spacing: 4) {
                        Text(licenses[place].names).font(.headline).accessibilityAddTraits(.isHeader)
                        Text(licenses[place].text).font(.caption)
                    }
                }
            }
            .textSelection(.enabled)
        } buttons: {}
        .task {
            guard let file = Bundle.main.url(forResource: "Licenses", withExtension: "txt") else { return }
            licenses = await Task.detached {
                let all = (try? String(contentsOf: file, encoding: .utf8)) ?? ""
                return all.components(separatedBy: "\n" + String(repeating: "-", count: 40) + "\n\n").map { part in
                    let halves = part.split(separator: "\n\n", maxSplits: 1)
                    return License(names: String(halves[0]), text: halves.count > 1 ? String(halves[1]) : "")
                }
            }.value
        }
    }
}

/// All of the log, before any of it leaves this device.
private struct DebugLogView: View {
    @State private var lines: [Substring] = []

    var body: some View {
        Screen("Log") {
            Text("It has no names, files or addresses. Anyone can read it once it's in a public report.")
            LazyVStack(alignment: .leading, spacing: 4) {
                ForEach(lines.indices, id: \.self) { Text(lines[$0]).font(.caption.monospaced()) }
            }
            .textSelection(.enabled)
        } buttons: {
            if let file = DebugLog.file { ShareLink("Share", item: file).labelStyle(.titleOnly).buttonStyle(.boundMain) }
        }
        .task {
            guard let file = DebugLog.file else { return }
            lines = await Task.detached { ((try? String(contentsOf: file, encoding: .utf8)) ?? "").split(separator: "\n") }.value
        }
    }
}
