import Foundation

/// Keeps tests, and several copies on one computer, apart from each other. Only in debug builds.
/// "PID" stands for a number that's different each time the app starts.
let profile: String? = {
    #if DEBUG
    let environment = ProcessInfo.processInfo.environment["BOUND_PROFILE"]
    let pid = String(ProcessInfo.processInfo.processIdentifier)
    #if os(iOS)
    // The share sheet gets no environment, so the app leaves it a note.
    let shared = UserDefaults(suiteName: appGroup)
    if isInShareSheet { return shared?.string(forKey: "profile") }
    shared?.set(environment, forKey: "profile")
    for name in ["BOUND_TEST_RELAY", "BOUND_TEST_THEIR_RELAY"] { shared?.set(ProcessInfo.processInfo.environment[name], forKey: name) }
    #endif
    return environment?.replacingOccurrences(of: "PID", with: pid)
    #else
    return nil
    #endif
}()

#if os(iOS)
/// What the app and its share sheet have in common.
let appGroup = "group.us.hauken.bound"
private let isInShareSheet = Bundle.main.bundleURL.pathExtension == "appex"
#endif

#if DEBUG
/// Where a relay for tests is.
func testRelay(_ name: String) -> String? {
    #if os(iOS)
    if isInShareSheet { return UserDefaults(suiteName: appGroup)?.string(forKey: name) }
    #endif
    return ProcessInfo.processInfo.environment[name]
}
#endif
