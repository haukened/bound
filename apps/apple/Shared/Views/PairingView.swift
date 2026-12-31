import SwiftUI

/// Adding a device or a person, from the code to the result.
struct PairingView: View {
    let pairing: PairingModel
    @Environment(AppModel.self) private var model
    @Environment(\.openURL) private var openURL
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        screen.onChange(of: scenePhase) {
            // An app in the background can't answer the other device. Results stay to be read.
            guard scenePhase == .background else { return }
            switch pairing.stage {
            case .warning, .ended, .problem: break
            default: model.stopPairing()
            }
        }
    }

    @ViewBuilder private var screen: some View {
        switch pairing.stage {
        case .code: codeScreen
        case .connecting, .working:
            Screen("Connecting") { ProgressView().accessibilityHidden(true) } buttons: { cancel }
        case .askToAdd(let name, let inHardware):
            Screen("Add \(name)?", subtitle: "It joins your devices.", symbol: otherSymbol) {
                if !inHardware { Text("Software keys").foregroundStyle(Color.boundTextSecondary) }
            } buttons: {
                Button("Add") { pairing.accept() }.buttonStyle(.boundMain).keyboardShortcut(.defaultAction)
                cancel
            }
        case .askToJoin(let name):
            Screen("Join \(name)?", symbol: otherSymbol) {} buttons: {
                Button("Join") { pairing.accept() }.buttonStyle(.boundMain).keyboardShortcut(.defaultAction)
                cancel
            }
        case .askToAddPerson(let name, let isKnown):
            Screen(
                isKnown ? "Add \(name) again?" : "Add \(name)?",
                subtitle: isKnown ? "\(name) is already added. Do this if sending doesn't work." : "You can send each other files.", symbol: "person"
            ) {} buttons: {
                Button("Add") { pairing.accept() }.buttonStyle(.boundMain).keyboardShortcut(.defaultAction)
                cancel
            }
        case .waiting(let name):
            Screen(isPerson ? "\(name) has to approve" : "Approve on \(name)", symbol: otherSymbol) {} buttons: { cancel }
        case .warning(let warning):
            WarningView(warning: warning) { pairing.start(pairing.entry) }
        case .ended(let ending):
            Screen(title(for: ending)) {
                if let detail = detail(for: ending) { Text(detail) }
            } buttons: {
                if ending == .tooManyWrongCodes { withoutTyping } else if ending != .unfinished || isPerson { startAgain }
                close
            }
            .onAppear { AccessibilityNotification.ScreenChanged().post() }
        case .problem(let problem, let opensSettings):
            Screen(problem.title) {
                if let detail = problem.detail { Text(detail) }
            } buttons: {
                if opensSettings {
                    Button("Settings") { openURL(localNetworkSettings) }.buttonStyle(.boundMain)
                    Button("Retry") { pairing.start(pairing.entry) }.buttonStyle(.boundSoft)
                } else {
                    startAgain
                }
                close
            }
        }
    }

    @ViewBuilder private var codeScreen: some View {
        switch pairing.entry {
        case .scan:
            #if os(iOS)
            ScanView(
                title: title, place: isPerson ? "on their phone" : "on your other device", found: pairing.scanned,
                enterCode: { pairing.start(.type) }, showCode: isPerson ? { pairing.start(.showCode) } : nil
            ) { cancel }
            #else
            EmptyView()
            #endif
        case .type:
            Screen("Enter code", subtitle: isPerson ? "From the person you're adding." : nil) {
                DigitsField { pairing.typed($0) }
            } buttons: {
                #if os(macOS)
                Button("Show a QR code") { pairing.start(.showCode) }.buttonStyle(.boundSoft)
                #endif
                cancel
            }
        case .showCode:
            Screen(title, subtitle: isPerson ? "Scan with Bound on their phone" : "Scan with Bound on your phone") {
                Group {
                    if let code = pairing.code { MovingCode(text: code.text, since: code.since) } else { Color.clear }
                }
                .frame(maxWidth: .infinity, minHeight: 320)
                if textSize.isAccessibilitySize { codeInstead }
            } buttons: {
                if !textSize.isAccessibilitySize { codeInstead }
                cancel
            }
        case .showDigits:
            Screen("Enter this code", subtitle: isPerson ? "On their device, to add a person." : "On your other device.") {
                Text(split(pairing.digits ?? ""))
                    .font(.system(size: 64, weight: .semibold).monospacedDigit())
                    .minimumScaleFactor(0.5)
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, minHeight: textSize.isAccessibilitySize ? 96 : 240)
                    .accessibilityLabel((pairing.digits ?? "").map(String.init).joined(separator: " "))
                    .accessibilityIdentifier("digits")
                if textSize.isAccessibilitySize { digitsInstead }
            } buttons: {
                if !textSize.isAccessibilitySize { digitsInstead }
                cancel
            }
        }
    }

    // With very large text these go below the code, which they'd otherwise push off the screen.
    @ViewBuilder private var codeInstead: some View {
        #if os(iOS)
        Button("Scan their code") { pairing.start(.scan) }.buttonStyle(.boundSoft)
        #endif
        Button("Use a code instead") { pairing.start(.showDigits) }.buttonStyle(.boundSoft)
    }

    @ViewBuilder private var digitsInstead: some View {
        Button("Show a QR code") { pairing.start(.showCode) }.buttonStyle(.boundSoft)
        Button("Enter a code") { pairing.start(.type) }.buttonStyle(.boundSoft)
    }

    /// What still works when no typed code does.
    private var withoutTyping: some View {
        #if os(iOS)
        Button("Scan the code") { pairing.start(.scan) }.buttonStyle(.boundMain)
        #else
        Button("Show a QR code") { pairing.start(.showCode) }.buttonStyle(.boundMain).keyboardShortcut(.defaultAction)
        #endif
    }

    private var cancel: some View {
        Button("Cancel") { model.stopPairing() }.buttonStyle(.boundSoft).keyboardShortcut(.cancelAction)
    }

    private var close: some View {
        Button("Close") { model.stopPairing() }.buttonStyle(.boundSoft).keyboardShortcut(.cancelAction)
    }

    private var startAgain: some View {
        Button("Start again") { pairing.start(pairing.entry) }.buttonStyle(.boundMain).keyboardShortcut(.defaultAction)
    }

    private func title(for ending: PairingEnding) -> String {
        switch ending {
        case .declined: "Not added, declined"
        case .expired: "Not added, code expired"
        case .unfinished: "Not finished"
        case .yourself: "Not added, that's you"
        case .tooManyPeople: "Not added, 500 people at most"
        case .twoHistories: "Not added, their devices changed twice"
        case .anotherAnswered: "Not added, another device answered"
        case .tooManyWrongCodes: "Not added, too many wrong codes"
        // The last three are warnings.
        case .cancelled, .failed, .wrongCode, .wrongCodeOthersNear, .codeUsedTwice: "Not added"
        }
    }

    private func detail(for ending: PairingEnding) -> String? {
        switch ending {
        case .unfinished where isPerson: "Add \(pairing.name ?? "them") again."
        case .unfinished: "Remove \(pairing.name ?? "the device"), then add it again."
        case .tooManyPeople: "Remove somebody first."
        case .twoHistories: "They have to settle it in Bound."
        // A Mac has no camera to scan with, but it can show a code to scan.
        #if os(iOS)
        case .anotherAnswered: "Show a new code, or scan it instead."
        case .tooManyWrongCodes: "Scan the code instead, or try again in an hour."
        #else
        case .anotherAnswered: "Show a new code, or a QR code on this Mac."
        case .tooManyWrongCodes: "Show a QR code instead, or try again in an hour."
        #endif
        default: nil
        }
    }

    private var isPerson: Bool { pairing.purpose == .person }
    private var title: String { isPerson ? "Add a person" : "Add a device" }

    private func split(_ digits: String) -> String { "\(digits.prefix(4)) \(digits.dropFirst(4))" }

    private var otherSymbol: String {
        if isPerson { return "person" }
        #if os(iOS)
        return "laptopcomputer"
        #else
        return "iphone"
        #endif
    }
}

/// Where the user can let Bound use the local network again.
let localNetworkSettings: URL = {
    #if os(iOS)
    URL(string: UIApplication.openSettingsURLString)!
    #else
    URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_LocalNetwork")!
    #endif
}()

/// Bound's one kind of loud warning. There's no way to go on.
struct WarningView: View {
    let warning: PairingModel.Warning
    let startAgain: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: Space.medium) {
            ScrollView {
                VStack(alignment: .leading, spacing: Space.medium) {
                    Image(systemName: "exclamationmark.triangle.fill").font(.system(size: 56)).accessibilityHidden(true)
                    Text(text.title).font(.largeTitle.bold()).accessibilityAddTraits(.isHeader)
                    Text(text.detail).font(.title3)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .scrollBounceBehavior(.basedOnSize)
            Button("Start again", action: startAgain).buttonStyle(.boundOnWarning)
        }
        .padding(Space.edge)
        .foregroundStyle(.white)
        .background(Color.boundWarning, ignoresSafeAreaEdges: .all)
        .onAppear { AccessibilityNotification.ScreenChanged().post() }
    }

    private var text: (title: String, detail: String) {
        switch warning {
        case .codeUsedTwice: ("Someone else used this code", "Someone may be interfering. Nothing was added.")
        case .codeForDevice: ("This code adds a device", "It's only for your own devices. Nothing was added.")
        case .codeForPerson: ("This code adds a person", "Nothing was added.")
        case .wrongCode: ("Wrong code", "Check that you're both adding the same thing. Nothing was added.")
        case .wrongCodeOthersNear: ("Wrong code", "Another device nearby answered. Type the code again.")
        }
    }
}

/// Eight boxes, split four and four. Goes on by itself after the last digit.
struct DigitsField: View {
    let done: (String) -> Void
    @State private var digits = ""
    @FocusState private var focused: Bool

    var body: some View {
        HStack(spacing: 4) {
            ForEach(0..<8, id: \.self) { index in
                if index == 4 { Spacer().frame(width: Space.small) }
                Text(index < digits.count ? String(Array(digits)[index]) : "")
                    .font(.title.weight(.semibold).monospacedDigit())
                    .minimumScaleFactor(0.4)
                    .frame(maxWidth: 48, minHeight: 52, maxHeight: .infinity)
                    .overlay {
                        RoundedRectangle(cornerRadius: Space.corner)
                            .strokeBorder(
                                focused && index == digits.count ? Color.boundLink : .boundFieldBorder,
                                lineWidth: focused && index == digits.count ? 2 : 1
                            )
                    }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityHidden(true)
        .overlay {
            // The real field is invisible on top, so the keyboard, pasting and VoiceOver work as usual.
            TextField("Code", text: $digits, prompt: Text(verbatim: ""))
                .textFieldStyle(.plain)
                .foregroundStyle(.clear)
                .tint(.clear)
                .focused($focused)
                #if os(iOS)
                .keyboardType(.numberPad)
                #endif
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .contentShape(.rect)
                .accessibilityLabel("Code, 8 digits")
        }
        .onChange(of: digits) {
            let clean = String(digits.filter { $0.isASCII && $0.isNumber }.prefix(8))
            if clean != digits { digits = clean }
            if clean.count == 8 { done(clean) }
        }
        .onAppear { focused = true }
    }
}
