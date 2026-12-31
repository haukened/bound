import SwiftUI

/// The screens about people. Each follows the list as it is now.
enum PeopleStep: Hashable {
    case person(Data)
    case rename(Data)
    case changes(Data)
    case files(Data)
    case approve

    @MainActor @ViewBuilder var screen: some View {
        switch self {
        case .person(let id): WithPerson(id: id) { PersonView(person: $0) }
        case .rename(let id): WithPerson(id: id) { RenameView(person: $0) }
        case .changes(let id): WithPerson(id: id) { ChangesView(person: $0) }
        case .files(let id): WithPerson(id: id) { PersonFilesView(person: $0) }
        case .approve: ApproveView()
        }
    }
}

/// Goes back once the person is gone, removed here or on another device.
private struct WithPerson<Content: View>: View {
    let id: Data
    @ViewBuilder let content: (PersonInfo) -> Content
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let person = model.people?.people.first { $0.id == id }
        Group {
            if let person { content(person) } else { Color.boundBackground }
        }
        .onChange(of: person == nil, initial: true) { if person == nil { dismiss() } }
    }
}

/// Everybody the owner added. Needs `DeviceNavigation` around it.
struct PeopleView: View {
    let identity: Identity
    @Environment(AppModel.self) private var model

    var body: some View {
        let people = model.people?.people ?? []
        Screen(people.isEmpty ? "No people" : "People", subtitle: people.isEmpty ? "Add someone who's with you." : nil) {
            ConflictCard(identity: identity)
            if identity.canChangeDevices(), people.contains(where: { $0.status == .needsApproval }) {
                Card {
                    NavigationLink(value: PeopleStep.approve) {
                        Row(title: "Sending paused", detail: "Some people need your approval") { Chevron() }
                    }
                    .buttonStyle(.plain)
                }
            }
            if !people.isEmpty {
                Card {
                    ForEach(people, id: \.id) { person in
                        NavigationLink(value: PeopleStep.person(person.id)) {
                            Row(title: person.name, detail: status(of: person), value: model.whenAdded(person), symbol: "person") { Chevron() }
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
            if !identity.canChangeDevices() { Text("This \(deviceKind) has limits, so it can't add people. Use another one.") }
        } buttons: {
            if identity.canChangeDevices() { Button("Add a person") { model.addPerson() }.buttonStyle(.boundMain) }
        }
    }

    private func status(of person: PersonInfo) -> String? {
        if person.status != .ready { return "Sending paused" }
        if model.newDevice(of: person) != nil { return "Added a device" }
        if person.newName != nil { return "New name" }
        return model.nearby.people.contains(person.id) ? "Nearby" : nil
    }
}

/// One person, and what can be changed about them.
private struct PersonView: View {
    let person: PersonInfo
    @Environment(AppModel.self) private var model
    @State private var asking = false

    private var canChange: Bool { if case .ready(let identity) = model.stage { identity.canChangeDevices() } else { false } }

    private var contact: String? {
        model.nearby.people.contains(person.id) ? "Nearby" : person.lastContact.map { "Last contact: \(shownDay($0))" }
    }

    var body: some View {
        let files = model.files.all.filter { $0.person == person.id }
        Screen(person.name, subtitle: contact) {
            if let problem {
                Card {
                    if person.status == .needsApproval, canChange {
                        NavigationLink(value: PeopleStep.approve) { Row(title: "Sending to \(person.name) paused", detail: problem) { Chevron() } }.buttonStyle(.plain)
                    } else {
                        Row(title: "Sending to \(person.name) paused", detail: problem) {}.accessibilityElement(children: .combine)
                    }
                }
            }
            Card {
                if canChange {
                    NavigationLink(value: PeopleStep.rename(person.id)) { Row(title: "Name", value: person.name) { Chevron() } }.buttonStyle(.plain)
                } else {
                    Row(title: "Name", value: person.name) {}.accessibilityElement(children: .combine)
                }
                if let name = person.newName {
                    if canChange {
                        Button { Task { await model.useNewName(of: person) } } label: { Row(title: "Now called \(name)", value: "Use", acts: true) {} }
                            .buttonStyle(.plain)
                            .disabled(model.busy)
                    } else {
                        Row(title: "Now called \(name)") {}
                    }
                }
                Row(title: "Sends through", value: person.relay ?? "Only nearby") {}.accessibilityElement(children: .combine)
                if person.changes.isEmpty {
                    devices {}.accessibilityElement(children: .combine)
                } else {
                    NavigationLink(value: PeopleStep.changes(person.id)) { devices { Chevron() } }.buttonStyle(.plain)
                }
                if !files.isEmpty {
                    NavigationLink(value: PeopleStep.files(person.id)) { Row(title: "Files", value: files.count.formatted()) { Chevron() } }.buttonStyle(.plain)
                }
            }
        } buttons: {
            if case .ready(let identity) = model.stage, model.receivingPeople.contains(where: { $0.id == person.id && $0.status == .ready }) {
                SendButton(identity: identity, receiver: .person(person))
            }
            if canChange { Button("Remove") { asking = true }.buttonStyle(.boundRemove).disabled(model.busy) }
        }
        .modifier(RemovePerson(person: person, isPresented: $asking))
        // Until the owner has left, the row says what's new.
        .onDisappear { model.sawChanges(of: person) }
    }

    private func devices<Trailing: View>(@ViewBuilder _ trailing: () -> Trailing) -> some View {
        Row(
            title: "Devices", detail: model.newDevice(of: person).map(news),
            value: person.devices == 1 ? "1 device" : "\(person.devices) devices", trailing: trailing
        )
    }

    private func news(_ change: PersonDeviceChange) -> String {
        "Added a device\(change.kind == .addedWithRecoveryKey ? " with the recovery key" : ""): \(shownDay(change.time))"
    }

    /// Why nothing can be sent to them.
    private var problem: String? {
        switch person.status {
        case .ready: nil
        case .needsApproval: "The device that added \(person.name) was removed or limited."
        case .changedTwice: "\(person.name)'s devices changed twice. \(person.name) has to settle it in Bound."
        case .changedForGood: "Remove \(person.name), then add each other again."
        }
    }
}

/// Asks before somebody is removed.
struct RemovePerson: ViewModifier {
    let person: PersonInfo?
    @Binding var isPresented: Bool
    var done: () -> Void = {}
    @Environment(AppModel.self) private var model

    func body(content: Content) -> some View {
        content.alert("Remove \(person?.name ?? "")?", isPresented: $isPresented, presenting: person) { person in
            Button("Cancel", role: .cancel) {}
            Button("Remove", role: .destructive) { Task { if await model.remove(person) { done() } } }
        } message: { _ in
            Text(["You can't send each other files any more. Files already saved stay.", waiting].compactMap { $0 }.joined(separator: " "))
        }
    }

    private var waiting: String? {
        let count = model.files.all.count { !$0.isSending && !$0.status.isOver && $0.person == person?.id }
        guard let person, count > 0 else { return nil }
        return count == 1 ? "1 file from \(person.name) is waiting and will be gone." : "\(count) files from \(person.name) are waiting and will be gone."
    }
}

/// What to call somebody, only on the owner's own devices.
private struct RenameView: View {
    let person: PersonInfo
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var name: String

    init(person: PersonInfo) {
        self.person = person
        _name = State(initialValue: person.name)
    }

    var body: some View {
        Screen("Name", subtitle: "Only your devices show it.") {
            Field(label: "Name", text: $name).onSubmit(save)
        } buttons: {
            Button("Save", action: save).buttonStyle(.boundMain).keyboardShortcut(.defaultAction).disabled(!canSave)
            if person.name != person.theirName {
                Button("Use \(person.theirName)") { rename(to: nil) }.buttonStyle(.boundSoft).disabled(model.busy)
            }
        }
    }

    private var canSave: Bool { isUsableName(name: name) && !model.busy }
    private func save() { if canSave { rename(to: name == person.theirName ? nil : name) } }
    private func rename(to name: String?) { Task { if await model.rename(person, to: name) { dismiss() } } }
}

/// What went to somebody and came from them.
private struct PersonFilesView: View {
    let person: PersonInfo
    @Environment(AppModel.self) private var model

    var body: some View {
        Screen("Files", subtitle: person.name) { FilesByDay(files: model.files.all.filter { $0.person == person.id }) } buttons: {}
            .filesProblem(model.files)
    }
}

extension PersonInfo {
    /// Why nothing can be sent to them, in a few words.
    var whyPaused: String? {
        switch status {
        case .ready: nil
        case .needsApproval: "Sending paused, needs your approval"
        case .changedTwice: "Sending paused, their devices changed twice"
        case .changedForGood: "Sending paused, add each other again"
        }
    }
}

/// What changed about somebody's devices, newest first.
private struct ChangesView: View {
    let person: PersonInfo

    var body: some View {
        Screen("Devices", subtitle: person.name) {
            Card {
                ForEach(Array(person.changes.enumerated().reversed()), id: \.offset) { _, change in
                    Row(title: change.title, detail: shownDay(change.time)) {}.accessibilityElement(children: .combine)
                }
            }
        } buttons: {}
    }
}

private extension PersonDeviceChange {
    var title: String {
        switch kind {
        case .added: "Device added"
        case .addedWithRecoveryKey: "Device added with the recovery key"
        case .removed: "Device removed"
        case .recoveryKeyReplaced: "Recovery key replaced"
        }
    }
}

/// Confirms the people that a device had added which is gone or limited now.
private struct ApproveView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var toRemove: PersonInfo?

    var body: some View {
        let waiting = model.people?.people.filter { $0.status == .needsApproval } ?? []
        Screen(waiting.count == 1 ? "Keep \(waiting[0].name)?" : "Keep these people?", subtitle: "The device that added them was removed or limited.") {
            PeopleToRemove(people: waiting, toRemove: $toRemove)
        } buttons: {
            Button(waiting.count == 1 ? "Keep" : "Keep all") { Task { await model.approvePeople() } }
                .buttonStyle(.boundMain).keyboardShortcut(.defaultAction).disabled(model.busy)
        }
        .modifier(RemovePerson(person: toRemove, isPresented: Binding(get: { toRemove != nil }, set: { if !$0 { toRemove = nil } })))
        .onChange(of: waiting.isEmpty) { if waiting.isEmpty { dismiss() } }
    }
}

/// After a recovery, the owner looks through the people that the relay had before anything goes to them.
struct CheckPeopleView: View {
    @Environment(AppModel.self) private var model
    @State private var toRemove: PersonInfo?
    @State private var hasRemoved = false

    var body: some View {
        Screen("Your people", subtitle: "Remove anyone who shouldn't be here.") {
            PeopleToRemove(people: model.people?.people ?? [], toRemove: $toRemove)
        } buttons: {
            Button(hasRemoved ? "Continue" : "Keep all") { Task { await model.keepPeople() } }
                .buttonStyle(.boundMain).keyboardShortcut(.defaultAction).disabled(model.busy)
        }
        .modifier(RemovePerson(person: toRemove, isPresented: Binding(get: { toRemove != nil }, set: { if !$0 { toRemove = nil } })) { hasRemoved = true })
    }
}

/// People with when they were added, since several can have the same name, and a way to remove each.
private struct PeopleToRemove: View {
    let people: [PersonInfo]
    @Binding var toRemove: PersonInfo?
    @Environment(AppModel.self) private var model

    var body: some View {
        Card {
            ForEach(people, id: \.id) { person in
                Button { toRemove = person } label: {
                    Row(title: person.name, detail: "Added \(shownDate(person.added))", value: "Remove", removes: true) {}
                }
                .buttonStyle(.plain)
            }
        }
        .disabled(model.busy)
    }
}

/// Says who was added, and asks whether they took the place of somebody with the same name.
struct AddedPersonView: View {
    let added: AddedPerson
    @Environment(AppModel.self) private var model
    @State private var toRemove: PersonInfo?

    var body: some View {
        let others = model.people?.people.filter { added.sameName.contains($0.id) } ?? []
        Screen("\(added.name) added", subtitle: others.isEmpty ? nil : "Did they replace one of these?", symbol: "person") {
            if !others.isEmpty { PeopleToRemove(people: others, toRemove: $toRemove) }
        } buttons: {
            Button(others.isEmpty ? "Done" : others.count == 1 ? "Keep both" : "Keep all") { model.finishAddingPerson() }
                .buttonStyle(.boundMain).keyboardShortcut(.defaultAction)
            if others.isEmpty, let person = model.receivingPeople.first(where: { $0.id == added.id && $0.status == .ready }), case .ready(let identity) = model.stage {
                SendButton(identity: identity, receiver: .person(person), title: "Send a file", isMain: false) { model.finishAddingPerson() }
            }
        }
        .modifier(
            RemovePerson(person: toRemove, isPresented: Binding(get: { toRemove != nil }, set: { if !$0 { toRemove = nil } })) { model.finishAddingPerson() }
        )
    }
}

/// What other people call the owner. Comes before the first person is added, and is in the settings.
struct OwnNameView: View {
    var isFirst = false
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""

    var body: some View {
        Screen("Your name", subtitle: "People see it when you add each other.") {
            Field(label: "Name", text: $name).onSubmit(save)
        } buttons: {
            Button(isFirst ? "Continue" : "Save", action: save).buttonStyle(.boundMain).keyboardShortcut(.defaultAction).disabled(!canSave)
            if isFirst { Button("Cancel") { model.stopAskingOwnName() }.buttonStyle(.boundSoft).keyboardShortcut(.cancelAction) }
        }
        .onAppear { name = model.people?.ownName ?? "" }
    }

    private var canSave: Bool { isUsableName(name: name) && !model.busy }
    private func save() {
        guard canSave else { return }
        Task { if await model.setOwnName(name), !isFirst { dismiss() } }
    }
}

/// Opens the owner's name for other people. Needs a `NavigationStack` around it.
struct OwnNameCard: View {
    let identity: Identity
    @Environment(AppModel.self) private var model

    var body: some View {
        Card {
            if identity.canChangeDevices() {
                NavigationLink { OwnNameView() } label: { Row(title: "Your name", value: model.people?.ownName) { Chevron() } }.buttonStyle(.plain)
            } else {
                Row(title: "Your name", value: model.people?.ownName) {}.accessibilityElement(children: .combine)
            }
        }
    }
}

/// "Dec 30, 2026"
func shownDate(_ time: UInt64) -> String { Date(timeIntervalSince1970: TimeInterval(time)).formatted(.dateTime.month().day().year()) }

/// "Today", or the date
func shownDay(_ time: UInt64) -> String {
    Calendar.current.isDateInToday(Date(timeIntervalSince1970: TimeInterval(time))) ? "Today" : shownDate(time)
}
