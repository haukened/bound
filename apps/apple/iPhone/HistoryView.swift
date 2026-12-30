import SwiftUI

/// The files of one day, or the latest ones.
struct FileList: View {
    let title: String
    let files: [TransferInfo]
    let identity: Identity
    /// Offers a broom next to the title, which clears the list.
    var clear: (() -> Void)?
    @ScaledMetric(relativeTo: .title3) private var icon = 22.0

    var body: some View {
        VStack(alignment: .leading, spacing: Space.small) {
            HStack {
                Text(title).font(.title3.weight(.semibold)).accessibilityAddTraits(.isHeader)
                Spacer(minLength: 0)
                if let clear {
                    // Large enough to tap, without moving the title.
                    Button(action: clear) {
                        Image("Sweep").resizable().frame(width: icon, height: icon).foregroundStyle(Color.boundLink)
                            .frame(minWidth: 44, minHeight: 44, alignment: .trailing)
                            .contentShape(.rect)
                    }
                        .buttonStyle(.plain)
                        .padding(.vertical, -12)
                        .accessibilityLabel("Clear")
                        .accessibilityHint("The files stay in History")
                }
            }
            Card {
                ForEach(files, id: \.key) { file in
                    NavigationLink(value: FileLink(id: file.key)) { FileRow(file: file, deviceName: identity.name(of: file.device)) {} }
                        .buttonStyle(.plain)
                }
            }
        }
    }
}

struct HistoryView: View {
    let identity: Identity
    @Environment(AppModel.self) private var model

    var body: some View {
        let days = Dictionary(grouping: model.files.all) { Calendar.current.startOfDay(for: $0.date) }
        Screen(days.isEmpty ? "No files" : "History") {
            ForEach(days.keys.sorted(by: >), id: \.self) { day in
                FileList(title: name(of: day), files: days[day] ?? [], identity: identity)
            }
        } buttons: {}
    }

    private func name(of day: Date) -> String {
        if Calendar.current.isDateInToday(day) { return "Today" }
        if Calendar.current.isDateInYesterday(day) { return "Yesterday" }
        return day.formatted(.dateTime.month().day().year())
    }
}
