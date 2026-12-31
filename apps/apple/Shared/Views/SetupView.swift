import SwiftUI

/// The first launch: a new identity, joining one that's on another device, or getting one back.
struct SetupView: View {
    @State private var next: Next?

    private enum Next { case create, join, recover }

    var body: some View {
        NavigationStack {
            Screen(nil) {
                ZStack {
                    // At least this high, and higher if large text needs it.
                    Color.clear.containerRelativeFrame(.vertical) { height, _ in height * 0.75 }
                    VStack(spacing: Space.group) {
                        Image(.wordmark)
                            .resizable()
                            .scaledToFit()
                            .frame(maxWidth: 220)
                            .accessibilityLabel("Bound")
                        if FreshStart.isNeeded {
                            VStack(spacing: Space.small) {
                                Text("Set up Bound again").font(.title2.bold()).accessibilityAddTraits(.isHeader)
                                Text("Bound has new keys that quantum computers can’t break. Set up each of your devices and add your people again. Your old recovery key no longer works. Files you saved are still there.")
                                    .foregroundStyle(Color.boundTextSecondary)
                            }
                            .multilineTextAlignment(.center)
                            .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    .frame(maxWidth: .infinity)
                }
            } buttons: {
                Button("Set up") { next = .create }
                    .buttonStyle(.boundMain)
                    .keyboardShortcut(.defaultAction)
                Button("Add this \(deviceKind)") { next = .join }
                    .buttonStyle(.boundSoft)
                Button("Use recovery key") { next = .recover }
                    .buttonStyle(.boundSoft)
            }
            .navigationDestination(item: $next) { next in
                switch next {
                case .create: NameView(purpose: .create)
                case .join: NameView(purpose: .join)
                case .recover: RecoverView()
                }
            }
        }
    }
}

struct NameView: View {
    enum Purpose {
        case create, join
        case recover(FoundIdentity)
    }

    let purpose: Purpose
    @Environment(AppModel.self) private var model
    @State private var name = "My \(deviceKind)"
    @State private var found: FoundIdentity?

    var body: some View {
        Screen("Name this \(deviceKind)") {
            Field(label: "Name", text: $name)
                .onSubmit(proceed)
        } buttons: {
            Button("Continue", action: proceed)
                .buttonStyle(.boundMain)
                .keyboardShortcut(.defaultAction)
                .disabled(!canProceed)
        }
        .navigationDestination(isPresented: Binding(get: { found != nil }, set: { if !$0 { found = nil } })) {
            if let found { LostDevicesView(found: found, name: name) }
        }
    }

    private var canProceed: Bool { isUsableName(name: name) && !model.busy }

    private func proceed() {
        guard canProceed else { return }
        switch purpose {
        case .create: Task { await model.create(named: name) }
        case .join: Task { await model.join(named: name) }
        case .recover(let identity): found = identity
        }
    }
}
