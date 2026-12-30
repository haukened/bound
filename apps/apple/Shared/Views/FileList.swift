import SwiftUI

/// The files of one day, or the latest ones.
struct FileList: View {
    let title: String
    let files: [TransferInfo]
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
                    #if os(iOS)
                    link(to: file)
                    #else
                    // One that was received opens in Finder.
                    if file.isSending { link(to: file) } else { ListedFile(file: file) }
                    #endif
                }
            }
        }
    }

    private func link(to file: TransferInfo) -> some View {
        NavigationLink(value: FileLink(id: file.key)) { FileRow(file: file) {} }.buttonStyle(.plain)
    }
}

/// Files grouped by day, the latest first.
struct FilesByDay: View {
    let files: [TransferInfo]

    var body: some View {
        let days = Dictionary(grouping: files) { Calendar.current.startOfDay(for: $0.date) }
        ForEach(days.keys.sorted(by: >), id: \.self) { day in FileList(title: name(of: day), files: days[day] ?? []) }
    }

    private func name(of day: Date) -> String {
        if Calendar.current.isDateInToday(day) { return "Today" }
        if Calendar.current.isDateInYesterday(day) { return "Yesterday" }
        return day.formatted(.dateTime.month().day().year())
    }
}
