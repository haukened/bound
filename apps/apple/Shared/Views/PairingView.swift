import SwiftUI

/// Adding a device, from the code to the result.
struct PairingView: View {
    let pairing: PairingModel
    @Environment(AppModel.self) private var model
    @Environment(\.openURL) private var openURL
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        screen.onChange(of: scenePhase) {
            // An app in the background can't answer the other device. Results stay to be read.
            guard scenePhase == .background else { return }
            switch pairing.stage {
            case .ended, .problem: break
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
        case .waiting(let name):
            Screen("Approve on \(name)", symbol: otherSymbol) {} buttons: { cancel }
        case .ended(.codeUsedTwice):
            CodeUsedTwiceWarning { pairing.start(pairing.entry) }
        case .ended(let ending):
            Screen(title(for: ending)) {
                if ending == .unfinished { Text("Remove \(pairing.name ?? "the device"), then add it again.") }
            } buttons: {
                if ending != .unfinished { startAgain }
                close
            }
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
            ScanView(title: "Add a device", place: "on your other device", found: pairing.scanned, enterCode: { pairing.start(.type) }) { cancel }
            #else
            EmptyView()
            #endif
        case .type:
            Screen("Enter code") {
                DigitsField { pairing.typed($0) }
            } buttons: {
                #if os(macOS)
                Button("Show a QR code") { pairing.start(.showCode) }.buttonStyle(.boundSoft)
                #endif
                cancel
            }
        case .showCode:
            Screen("Add a device", subtitle: "Scan with Bound on your phone") {
                Group {
                    if let code = pairing.code { MovingCode(text: code.text, since: code.since) } else { Color.clear }
                }
                .frame(maxWidth: .infinity, minHeight: 320)
            } buttons: {
                Button("Use a code instead") { pairing.start(.showDigits) }.buttonStyle(.boundSoft)
                cancel
            }
        case .showDigits:
            Screen("Enter this code", subtitle: "On your other device.") {
                Text(split(pairing.digits ?? ""))
                    .font(.system(size: 64, weight: .semibold).monospacedDigit())
                    .minimumScaleFactor(0.5)
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, minHeight: 240)
                    .accessibilityLabel((pairing.digits ?? "").map(String.init).joined(separator: " "))
                    .accessibilityIdentifier("digits")
            } buttons: {
                Button("Show a QR code") { pairing.start(.showCode) }.buttonStyle(.boundSoft)
                Button("Enter a code") { pairing.start(.type) }.buttonStyle(.boundSoft)
                cancel
            }
        }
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
        case .wrongCode: "Not added, wrong code"
        case .declined: "Not added, declined"
        case .expired: "Not added, code expired"
        case .unfinished: "Not finished"
        case .cancelled, .failed, .codeUsedTwice, .yourself, .tooManyPeople, .twoHistories: "Not added"
        }
    }

    private func split(_ digits: String) -> String { "\(digits.prefix(4)) \(digits.dropFirst(4))" }

    private var otherSymbol: String {
        #if os(iOS)
        "laptopcomputer"
        #else
        "iphone"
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

/// Bound's one loud warning. There's no way to go on.
struct CodeUsedTwiceWarning: View {
    let startAgain: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: Space.medium) {
            ScrollView {
                VStack(alignment: .leading, spacing: Space.medium) {
                    Image(systemName: "exclamationmark.triangle.fill").font(.system(size: 56)).accessibilityHidden(true)
                    Text("Someone else used this code").font(.largeTitle.bold()).accessibilityAddTraits(.isHeader)
                    Text("Someone may be interfering. Nothing was added.").font(.title3)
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
