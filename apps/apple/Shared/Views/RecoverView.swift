import SwiftUI

/// Getting the identity back after losing every device. Needs a `NavigationStack` around it.
struct RecoverView: View {
    @Environment(AppModel.self) private var model
    @State private var words = ""
    @State private var wrong = false
    @State private var hasWords = false

    var body: some View {
        Screen("Enter your 24 words") {
            RecoveryKeyField(label: "Recovery key", words: $words, wrong: $wrong)
        } buttons: {
            Button("Continue") {
                // A typo is found here, before the relay hears anything.
                if areRecoveryWords(words: words) { hasWords = true } else { wrong = true }
            }
            .buttonStyle(.boundMain)
            .disabled(!RecoveryKeyField.isComplete(words))
            .keyboardShortcut(.defaultAction)
        }
        .modifier(HiddenInAppSwitcher())
        .navigationDestination(isPresented: $hasWords) { FindView(words: words) }
    }
}

/// Asks where the relay is, and finds the owner's devices there.
private struct FindView: View {
    let words: String
    @Environment(AppModel.self) private var model
    @State private var address = ""
    @State private var problem: String?
    @State private var found: FoundIdentity?

    var body: some View {
        Screen("Enter your relay's address", subtitle: "Your relay has a list of your devices. Without a relay, you have to set up Bound again.") {
            Field(label: "Address", text: $address, problem: problem)
                .autocorrectionDisabled()
                #if os(iOS)
                .textInputAutocapitalization(.never)
                .keyboardType(.URL)
                #endif
                .onChange(of: address) { problem = nil }
                .onSubmit(find)
        } buttons: {
            Button("Continue", action: find)
                .buttonStyle(.boundMain)
                .disabled(address.isEmpty || model.busy)
                .keyboardShortcut(.defaultAction)
        }
        .navigationDestination(isPresented: Binding(get: { found != nil }, set: { if !$0 { found = nil } })) {
            if let found { NameView(purpose: .recover(found)) }
        }
    }

    private func find() {
        guard !address.isEmpty, !model.busy else { return }
        Task {
            do {
                found = try await model.findIdentity(words: words, address: address)
            } catch RecoveryError.WrongAddress {
                problem = "Not an address"
            } catch RecoveryError.NotFound {
                model.problem = .init(title: "No devices found", detail: "Check the address and your 24 words. If both are right, set up Bound again.")
            } catch RecoveryError.Offline {
                model.problem = .init(title: "Relay offline", detail: "Check the address, or try again later.")
            } catch RecoveryError.TooOld {
                model.problem = .init(title: "Relay too old", detail: "Update your relay. A recovery key from before version 0.5.0 no longer works.")
            } catch RecoveryError.WrongTime {
                model.problem = .init(title: "Clock is wrong", detail: "Check the date and time on this \(deviceKind).")
            } catch {
                model.problem = .init(title: "Not a Bound relay", detail: "Check the address.")
            }
        }
    }
}

/// The owner's old devices, to remove those that are lost while this one joins.
struct LostDevicesView: View {
    let found: FoundIdentity
    let name: String
    @Environment(AppModel.self) private var model
    @State private var kept: Set<Data> = []

    var body: some View {
        Screen("Remove lost devices", subtitle: "They won't get any more of your files.") {
            Card {
                ForEach(found.devices(), id: \.id) { device in
                    SwitchRow(title: device.name ?? "Unnamed device", isOn: Binding(
                        get: { !kept.contains(device.id) },
                        set: { if $0 { kept.remove(device.id) } else { kept.insert(device.id) } }
                    ))
                }
            }
        } buttons: {
            Button("Continue") {
                Task { await model.recover(found, named: name, removing: found.devices().filter { !kept.contains($0.id) }) }
            }
            .buttonStyle(.boundMain)
            .disabled(model.busy)
            .keyboardShortcut(.defaultAction)
        }
    }
}
