import LocalAuthentication

enum PresenceError: Error {
    case noPasscode
    case notConfirmed
}

/// Asks for Face ID, Touch ID or the passcode. macOS shows `reason` after "Bound is trying to",
/// while iOS shows it on a line of its own.
func confirmOwner(_ reason: String) async throws -> LAContext {
    #if os(iOS)
    let reason = reason.prefix(1).uppercased() + reason.dropFirst()
    #endif
    return try await askOwner {
        let context = LAContext()
        try await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason)
        return context
    }
}

/// Asks up to three times. The system gives up if its own screen takes more than five seconds to come, as
/// it can on a busy device. Then the owner hasn't seen anything, and mustn't be taken to have said no.
func askOwner<Answer>(isolation: isolated (any Actor)? = #isolation, _ ask: () async throws -> Answer) async throws -> Answer {
    for left in [2, 1, 0] {
        do {
            return try await ask()
        } catch let error as LAError where error.code == .passcodeNotSet {
            throw PresenceError.noPasscode
        } catch let error as LAError where [.userCancel, .appCancel, .systemCancel, .userFallback].contains(error.code) {
            throw PresenceError.notConfirmed
        } catch where left == 0 {
            throw error
        } catch {}
    }
    throw PresenceError.notConfirmed
}
