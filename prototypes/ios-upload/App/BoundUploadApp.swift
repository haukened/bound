import SwiftUI
import UserNotifications

final class AppDelegate: NSObject, UIApplicationDelegate {
    func application(_ app: UIApplication, didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        Log.add("app_launched", ["state": app.applicationState == .background ? "background" : "foreground",
                                 "unlocked_since_boot": "\(app.isProtectedDataAvailable)"])
        Uploader.shared.reconnect()
        #if DEBUG
        SelfTest.runIfAsked()
        #endif
        return true
    }
    func application(_ app: UIApplication, handleEventsForBackgroundURLSession id: String, completionHandler: @escaping () -> Void) {
        Uploader.shared.handleEvents(id, completion: completionHandler)
    }
}

@main
struct BoundUploadApp: App {
    @UIApplicationDelegateAdaptor private var delegate: AppDelegate
    var body: some Scene { WindowGroup { ContentView() } }
}

struct ContentView: View {
    @State private var server = Settings.server?.absoluteString ?? ""
    @State private var token = ""
    @State private var hasToken = Settings.token != nil
    @State private var parts = Settings.parts
    @State private var order = Settings.order
    @State private var delay = Settings.delaySeconds
    @State private var transfers: [Transfer] = []
    @State private var testFile: URL?
    @State private var making = false
    @State private var note = ""
    @State private var activity: [String: Uploader.Activity] = [:]
    @Environment(\.scenePhase) private var phase

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField("https://upload.example.com", text: $server).keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                    SecureField("Token", text: $token)
                    Button("Save", action: save)
                } header: { Text("Server") } footer: {
                    Text(note.isEmpty ? (hasToken ? "A token is saved. Enter a new one to replace it." : "Enter the address and token, then save.") : note)
                }
                Section {
                    Picker("Part size", selection: $parts) { ForEach(PartChoice.allCases) { Text($0.rawValue).tag($0) } }
                    Picker("Order", selection: $order) { ForEach(OrderChoice.allCases) { Text($0.rawValue).tag($0) } }
                    Picker("Start", selection: $delay) { Text("Now").tag(0); Text("After 2 minutes").tag(120) }
                } header: { Text("How to upload") } footer: {
                    Text("One request needs a server that allows parts as large as the file.")
                }
                Section("Test file") {
                    ForEach([10, 100, 1000], id: \.self) { mb in
                        Button("Make a \(mb) MB file") { make(mb) }.disabled(making)
                    }
                    if making { ProgressView() }
                    if let testFile {
                        ShareLink("Share \(testFile.lastPathComponent)", item: testFile)
                    }
                }
                Section("Transfers") {
                    if transfers.isEmpty { Text("None yet").foregroundStyle(.secondary) }
                    ForEach(transfers) { TransferRow(transfer: $0, activity: activity[$0.id], changed: reload) }
                }
                Section { ShareLink("Share the event log", item: Files.log) }
            }
            .navigationTitle("Bound Upload Test")
            .refreshable { await reload() }
        }
        .onChange(of: parts) { Settings.parts = parts }
        .onChange(of: order) { Settings.order = order }
        .onChange(of: delay) { Settings.delaySeconds = delay }
        .onChange(of: phase, initial: true) {
            if phase == .active { Uploader.shared.reconnect() }
            Log.add("app_phase", ["phase": "\(phase)"])
        }
        .task {
            // Polling keeps the state true even when an event is missed, which P3 depends on.
            while !Task.isCancelled {
                if phase != .background { await reload() }
                try? await Task.sleep(for: .seconds(1))
            }
        }
    }

    private func reload() async {
        let all = Transfer.all()
        var now: [String: Uploader.Activity] = [:]
        for t in all where !t.stored { now[t.id] = await Uploader.shared.activity(t) }
        // Read again: a part may have finished while the system was being asked.
        (transfers, activity) = (all.compactMap { Transfer.load($0.id) }, now)
    }

    private func save() {
        let address = server.trimmingCharacters(in: .whitespaces)
        guard let url = URL(string: address), ["http", "https"].contains(url.scheme), url.host()?.isEmpty == false else {
            note = "Enter a full address, starting with https://"
            return
        }
        let entered = token.trimmingCharacters(in: .whitespaces)
        if !entered.isEmpty { Settings.token = entered }
        hasToken = Settings.token != nil
        guard hasToken, entered.isEmpty || Settings.token == entered else {
            note = entered.isEmpty ? "Enter the token too." : "The token couldn't be saved. Try again."
            return
        }
        Settings.server = url
        token = ""
        note = "Saved."
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in }
    }

    private func make(_ mb: Int) {
        making = true
        Task.detached {
            let url = try? TestFile.make(megabytes: mb)
            await MainActor.run {
                testFile = url
                making = false
                if url == nil { note = "Couldn't make the test file. Check free space." }
            }
        }
    }
}

enum TestFile {
    /// Random content, so nothing along the way can compress it.
    static func make(megabytes: Int) throws -> URL {
        let url = FileManager.default.temporaryDirectory.appending(path: "test-\(megabytes)MB.bin")
        FileManager.default.createFile(atPath: url.path, contents: nil)
        let f = try FileHandle(forWritingTo: url)
        defer { try? f.close() }
        for _ in 0..<megabytes {
            try autoreleasepool {
                var d = Data(count: 1_000_000)
                d.withUnsafeMutableBytes { arc4random_buf($0.baseAddress, $0.count) }
                try f.write(contentsOf: d)
            }
        }
        return url
    }
}

struct TransferRow: View {
    let transfer: Transfer
    /// Nil until the system has been asked, so an upload in progress never offers Resume.
    let activity: Uploader.Activity?
    let changed: () async -> Void
    @State private var answer = ""
    @State private var busy = false

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(transfer.name).font(.headline)
            Text("\(transfer.created.formatted(date: .omitted, time: .standard)) · \(transfer.id.prefix(4)) · \(transfer.size.formatted(.byteCount(style: .file))) · \(transfer.partChoice) · \(transfer.order.lowercased())")
                .font(.caption).foregroundStyle(.secondary)
            Text(state)
            if !answer.isEmpty { Text("Server: \(answer)").font(.caption) }
            ViewThatFits { HStack { buttons }; VStack(alignment: .leading) { buttons } }
                .buttonStyle(.bordered).disabled(busy)
        }
    }

    @ViewBuilder private var buttons: some View {
        Button("Ask server") { run { answer = await Uploader.shared.serverState(transfer) } }
        if !transfer.stored, activity?.parts.isEmpty == true {
            Button("Resume") {
                run {
                    do { try await Uploader.shared.start(transfer, delay: 0) } catch { answer = error.localizedDescription }
                }
            }
        }
        Button("Delete", role: .destructive) {
            run {
                if await !Uploader.shared.delete(transfer) { answer = "couldn't delete its copy. Try again." }
            }
        }
    }

    private func run(_ work: @escaping () async -> Void) {
        busy = true
        Task { await work(); await changed(); busy = false }
    }

    private var state: String {
        if transfer.stored { return "Stored on the server." }
        guard let activity else { return "Checking…" }
        let left = transfer.missing.count == 1 ? "1 part left." : "\(transfer.missing.count) parts left."
        if activity.parts.isEmpty { return "Stopped\(reason). \(left)" }
        if let start = transfer.notBefore, start > .now, activity.sent == 0 {
            return "Scheduled. Starts after \(start.formatted(date: .omitted, time: .standard)). \(left)"
        }
        if activity.sent == 0 { return "Waiting to send. \(left)" }
        return "Uploading. \(left) Keep your phone on, and don't close this app in the App Switcher."
    }

    private var reason: String {
        switch transfer.problem {
        case nil: ""
        case "401": ": the server refused the token (401)"
        case "413": ": the server doesn't allow parts this large (413)"
        case "force-quit": ": the app was closed in the App Switcher"
        case let other?: " (\(other))"
        }
    }
}

#if DEBUG
/// Lets a simulator run be checked from the command line, against a local server.
enum SelfTest {
    static func runIfAsked() {
        let env = ProcessInfo.processInfo.environment
        guard let server = env["SELFTEST_SERVER"], let token = env["SELFTEST_TOKEN"] else { return }
        Settings.server = URL(string: server)
        Settings.token = token
        Settings.parts = .mib32
        Settings.order = env["SELFTEST_ORDER"].flatMap(OrderChoice.init) ?? .allAtOnce
        Settings.delaySeconds = env["SELFTEST_DELAY"].flatMap(Int.init) ?? 0
        if env["SELFTEST_SETUP_ONLY"] != nil { return }
        Task.detached {
            do {
                let file = try TestFile.make(megabytes: 100)
                let t = try prepare(file: file, name: file.lastPathComponent, type: "public.data") { _ in }
                try await Uploader.shared.start(t, delay: Settings.delaySeconds)
            } catch { Log.add("selftest_failed", ["error": "\(error)"]) }
        }
    }
}
#endif
