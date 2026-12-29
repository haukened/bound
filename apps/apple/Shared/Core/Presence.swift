import LocalAuthentication

enum PresenceError: Error {
    case noPasscode
    case notConfirmed
}

/// Asks for Face ID, Touch ID or the passcode. macOS shows `reason` after "Bound is trying to",
/// while iOS shows it on a line of its own.
func confirmOwner(_ reason: String) async throws -> LAContext {
    let context = LAContext()
    #if os(iOS)
    let reason = reason.prefix(1).uppercased() + reason.dropFirst()
    #endif
    do {
        try await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason)
        return context
    } catch let error as LAError where error.code == .passcodeNotSet {
        throw PresenceError.noPasscode
    } catch {
        throw PresenceError.notConfirmed
    }
}
