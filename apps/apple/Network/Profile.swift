import Foundation

/// Keeps tests, and several copies on one computer, apart from each other. Only in debug builds.
/// "PID" stands for a number that's different each time the app starts.
let profile: String? = {
    #if DEBUG
    let pid = String(ProcessInfo.processInfo.processIdentifier)
    return testSettings["BOUND_PROFILE"]?.replacingOccurrences(of: "PID", with: pid)
    #else
    return nil
    #endif
}()

#if DEBUG
/// What tests ask for. iOS gives the share sheet and notifications no environment, and none to the app
/// either if it starts that itself, such as after a tap on a notification. So the app leaves a note, which
/// counts for 10 minutes.
let testSettings: [String: String] = {
    let environment = ProcessInfo.processInfo.environment.filter { $0.key.hasPrefix("BOUND_") }
    #if os(iOS)
    let shared = UserDefaults(suiteName: appGroup)
    if environment["BOUND_PROFILE"] == nil {
        guard let note = shared?.dictionary(forKey: "test") as? [String: String], let time = note["time"].flatMap(Double.init),
              abs(Date.now.timeIntervalSince1970 - time) < 600 else { return environment }
        return note
    }
    shared?.set(environment.merging(["time": "\(Date.now.timeIntervalSince1970)"]) { $1 }, forKey: "test")
    #endif
    return environment
}()
#endif

#if os(iOS)
/// What the app, its share sheet and its notifications have in common.
let appGroup = "group.us.hauken.bound"
#endif

#if DEBUG
/// Where a relay for tests is. Some tests change it meanwhile.
func testRelay(_ name: String) -> String? { ProcessInfo.processInfo.environment[name] ?? testSettings[name] }
#endif
