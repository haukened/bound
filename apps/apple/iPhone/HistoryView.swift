import SwiftUI

/// The files of one day, or the latest ones.
struct FileList: View {
    let title: String
    let files: [TransferInfo]
    let identity: Identity

    var body: some View {
        VStack(alignment: .leading, spacing: Space.small) {
            Text(title).font(.title3.weight(.semibold)).accessibilityAddTraits(.isHeader)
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
