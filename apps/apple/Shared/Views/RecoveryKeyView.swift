import SwiftUI

/// Shows the recovery words, then asks for three of them back.
struct RecoveryKeyView: View {
    let words: [String]
    let identityID: Data

    @Environment(AppModel.self) private var model
    @State private var checking = false

    var body: some View {
        NavigationStack {
            Screen("Recovery key") {
                Text("Write these 24 words down. Bound can't recover them.")
                WordList(words: words)
            } buttons: {
                Button("Continue") { checking = true }
                    .buttonStyle(.boundMain)
                    .keyboardShortcut(.defaultAction)
                #if os(iOS)
                ViewThatFits {
                    HStack(spacing: Space.small) { otherButtons }
                    VStack(spacing: Space.small) { otherButtons }
                }
                #else
                otherButtons
                #endif
            }
            .navigationDestination(isPresented: $checking) { CheckView(words: words) }
        }
        .modifier(HiddenInAppSwitcher())
    }

    @ViewBuilder private var otherButtons: some View {
        Button("Print") { printRecoverySheet(words: words, identityID: identityID) }.buttonStyle(.boundSoft)
        Button("Later") { model.saveWordsLater() }.buttonStyle(.boundSoft)
    }
}

/// Asks for the current words, then swaps them for new ones.
struct ReplaceKeyView: View {
    @Environment(AppModel.self) private var model
    @State private var words = ""
    @State private var wrong = false

    var body: some View {
        Screen("Replace recovery key") {
            Text("Your old recovery key will stop working.")
            RecoveryKeyField(label: "Current 24 words", words: $words, wrong: $wrong)
            Text("Without these words it can't be replaced. You'd have to set up Bound again.")
                .font(.subheadline)
                .foregroundStyle(Color.boundTextSecondary)
        } buttons: {
            Button("Replace") {
                Task { wrong = !(await model.replaceRecoveryKey(words)) }
            }
            .buttonStyle(.boundMain)
            .disabled(!RecoveryKeyField.isComplete(words) || model.busy)
        }
        .modifier(HiddenInAppSwitcher())
    }
}

/// Takes all 24 words at once.
struct RecoveryKeyField: View {
    let label: String
    @Binding var words: String
    @Binding var wrong: Bool

    static func isComplete(_ words: String) -> Bool { words.split(whereSeparator: \.isWhitespace).count >= 24 }

    var body: some View {
        Field(label: label, text: $words, problem: wrong ? "Wrong words" : nil, lines: 5)
            .autocorrectionDisabled()
            #if os(iOS)
            .textInputAutocapitalization(.never)
            .keyboardType(.asciiCapable)
            #endif
            .onChange(of: words) { wrong = false }
    }
}

/// Keeps recovery words out of the app switcher's pictures.
struct HiddenInAppSwitcher: ViewModifier {
    @Environment(\.scenePhase) private var scenePhase

    func body(content: Content) -> some View {
        #if os(iOS)
        content.overlay { if scenePhase != .active { Color.boundBackground.ignoresSafeArea() } }
        #else
        content
        #endif
    }
}

/// Numbered words, read down each column.
struct WordList: View {
    let words: [String]

    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        HStack(alignment: .top, spacing: Space.medium) {
            ForEach(0..<columns, id: \.self) { column in
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(column * rows..<(column + 1) * rows, id: \.self) { index in
                        HStack(alignment: .firstTextBaseline, spacing: Space.small) {
                            Text("\(index + 1)")
                                .monospacedDigit()
                                .foregroundStyle(Color.boundTextSecondary)
                                .frame(minWidth: 24, alignment: .trailing)
                            Text(words[index]).fontWeight(.semibold)
                        }
                        .accessibilityElement(children: .combine)
                        .accessibilityIdentifier("word-\(index + 1)")
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(Space.medium)
        .background(Color.boundCard, in: .rect(cornerRadius: Space.corner))
    }

    private var rows: Int { words.count / columns }

    private var columns: Int {
        #if os(iOS)
        textSize.isAccessibilitySize ? 1 : 2
        #else
        3
        #endif
    }
}

private struct CheckView: View {
    let words: [String]

    @Environment(AppModel.self) private var model
    @State private var asked: [Int]
    @State private var answers = ["", "", ""]
    @State private var wrong: Set<Int> = []

    init(words: [String]) {
        self.words = words
        _asked = State(initialValue: Array(words.indices.shuffled().prefix(3)).sorted())
    }

    var body: some View {
        Screen("Enter words \(asked[0] + 1), \(asked[1] + 1) and \(asked[2] + 1)") {
            ForEach(0..<3, id: \.self) { index in
                Field(
                    label: "Word \(asked[index] + 1)",
                    text: $answers[index],
                    problem: wrong.contains(index) ? "Wrong word" : nil
                )
                .autocorrectionDisabled()
                #if os(iOS)
                .textInputAutocapitalization(.never)
                .keyboardType(.asciiCapable)
                #endif
                .onChange(of: answers[index]) { wrong.remove(index) }
            }
        } buttons: {
            Button("Continue", action: check)
                .buttonStyle(.boundMain)
                .keyboardShortcut(.defaultAction)
                .disabled(answers.contains("") || model.busy)
        }
    }

    private func check() {
        wrong = Set((0..<3).filter {
            answers[$0].trimmingCharacters(in: .whitespacesAndNewlines).lowercased() != words[asked[$0]]
        })
        guard wrong.isEmpty else { return }
        Task { await model.wordsSaved() }
    }
}
