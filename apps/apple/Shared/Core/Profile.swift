import Foundation

/// Keeps tests, and several copies on one computer, apart from each other. Only in debug builds.
/// "PID" stands for a number that's different each time the app starts.
let profile: String? = {
    #if DEBUG
    let pid = String(ProcessInfo.processInfo.processIdentifier)
    return ProcessInfo.processInfo.environment["BOUND_PROFILE"]?.replacingOccurrences(of: "PID", with: pid)
    #else
    return nil
    #endif
}()
