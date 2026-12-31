import CryptoKit
import Foundation
import LocalAuthentication

private let log = Log("keys")

/// This device's private keys. They are in Secure Enclave wherever there is one, and then what's kept here
/// is useless on any other device.
struct OwnKeys: Codable, Sendable {
    private let inHardware: Bool
    /// ML-DSA-65.
    private let signing: Data
    private let admin: Data
    /// ML-KEM-768 and P-256. What's sealed for this device opens only with both.
    private let mlKem: Data
    private let point: Data

    /// Makes new keys. The admin key works only after Face ID, Touch ID or the passcode.
    static func make() throws -> OwnKeys {
        guard SecureEnclave.isAvailable else { return try inSoftware() }
        let background = try access(kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly, .privateKeyUsage)
        let present = try canCheckPresence
            ? access(kSecAttrAccessibleWhenUnlockedThisDeviceOnly, [.privateKeyUsage, .userPresence]) : background
        return try OwnKeys(
            inHardware: true,
            signing: SecureEnclave.MLDSA65.PrivateKey(accessControl: background).dataRepresentation,
            admin: SecureEnclave.MLDSA65.PrivateKey(accessControl: present).dataRepresentation,
            mlKem: SecureEnclave.MLKEM768.PrivateKey(accessControl: background).dataRepresentation,
            point: SecureEnclave.P256.KeyAgreement.PrivateKey(accessControl: background).dataRepresentation
        )
    }

    /// For a Mac without Secure Enclave, and for tests.
    static func inSoftware() throws -> OwnKeys {
        try OwnKeys(
            inHardware: false,
            signing: MLDSA65.PrivateKey().integrityCheckedRepresentation,
            admin: MLDSA65.PrivateKey().integrityCheckedRepresentation,
            mlKem: MLKEM768.PrivateKey().integrityCheckedRepresentation,
            point: P256.KeyAgreement.PrivateKey().rawRepresentation
        )
    }

    /// Whether the key itself can check that the owner is there. The app asks in any case.
    private static var canCheckPresence: Bool {
        #if targetEnvironment(simulator)
        false
        #else
        // Nobody is there while tests run. Release builds have no profiles.
        profile == nil
        #endif
    }

    func publicKeys() throws -> DeviceKeys {
        guard inHardware else {
            return try DeviceKeys(
                signing: MLDSA65.PrivateKey(integrityCheckedRepresentation: signing).publicKey.rawRepresentation,
                agreement: MLKEM768.PrivateKey(integrityCheckedRepresentation: mlKem).publicKey.rawRepresentation + ownPoint(),
                admin: MLDSA65.PrivateKey(integrityCheckedRepresentation: admin).publicKey.rawRepresentation,
                inHardware: false
            )
        }
        return try DeviceKeys(
            signing: SecureEnclave.MLDSA65.PrivateKey(dataRepresentation: signing).publicKey.rawRepresentation,
            agreement: SecureEnclave.MLKEM768.PrivateKey(dataRepresentation: mlKem).publicKey.rawRepresentation + ownPoint(),
            admin: SecureEnclave.MLDSA65.PrivateKey(dataRepresentation: admin).publicKey.rawRepresentation,
            inHardware: true
        )
    }

    /// Signs a change to the owner's devices. `context` must already be confirmed by the owner.
    /// Secure Enclave checks that itself. For software keys, only this app does.
    func signChange(_ bytes: Data, confirmed context: LAContext) throws -> Data {
        guard inHardware else { return try MLDSA65.PrivateKey(integrityCheckedRepresentation: admin).signature(for: bytes) }
        return try SecureEnclave.MLDSA65.PrivateKey(dataRepresentation: admin, authenticationContext: context).signature(for: bytes)
    }

    /// Signs with the key that works in the background. It never signs changes to the owner's devices.
    func sign(_ message: Data) throws -> Data {
        guard inHardware else { return try MLDSA65.PrivateKey(integrityCheckedRepresentation: signing).signature(for: message) }
        return try timed("Signed, in ms") { try SecureEnclave.MLDSA65.PrivateKey(dataRepresentation: signing).signature(for: message) }
    }

    /// Opens an owner secret that another device sealed for this one.
    /// Returns nothing if it isn't a secret for this device. Throws if the hardware refuses, as it may be
    /// locked.
    func open(_ secret: SealedOwnerSecret) throws -> NewSecret? {
        guard let bytes = try open(secret.ciphertext, share: secret.encapsulatedKey, for: .ownerSecret), bytes.count == 32 else { return nil }
        return NewSecret(number: secret.number, bytes: bytes)
    }

    /// Opens the outer seal of a file key.
    func open(_ key: SealedFileKey) throws -> Data {
        guard let bytes = try open(key.ciphertext, share: key.encapsulatedKey, for: .fileKey, context: key.context) else {
            throw CryptoKitError.authenticationFailure
        }
        return bytes
    }

    /// Opens the key of a note that a person's device left. It's sealed for each of the owner's devices, and
    /// the others can't be told apart from it. Returns nothing if none is for this one.
    func open(_ keys: [SealedNoteKey], context: Data) throws -> Data? {
        for key in keys {
            if let bytes = try open(key.ciphertext, share: key.encapsulatedKey, for: .noteKey, context: context) { return bytes }
        }
        return nil
    }

    /// Each private key does its part here, and the core joins the two results. Returns nothing if this
    /// wasn't sealed for this device, or somebody altered it.
    private func open(_ sealed: Data, share: Data, for purpose: SealedFor, context: Data = Data()) throws -> Data? {
        let forMLKEM = Data(share.prefix(1088))
        guard share.count == 1088 + 65, let theirs = try? P256.KeyAgreement.PublicKey(x963Representation: share.dropFirst(1088)) else { return nil }
        let (one, other): (SymmetricKey, SharedSecret) = if inHardware {
            try timed("Opened, in ms") {
                try (
                    SecureEnclave.MLKEM768.PrivateKey(dataRepresentation: mlKem).decapsulate(forMLKEM),
                    SecureEnclave.P256.KeyAgreement.PrivateKey(dataRepresentation: point).sharedSecretFromKeyAgreement(with: theirs)
                )
            }
        } else {
            try (
                MLKEM768.PrivateKey(integrityCheckedRepresentation: mlKem).decapsulate(forMLKEM),
                P256.KeyAgreement.PrivateKey(rawRepresentation: point).sharedSecretFromKeyAgreement(with: theirs)
            )
        }
        return try openSealed(
            purpose: purpose, encapsulatedKey: share, ciphertext: sealed, context: context,
            mlKem: one.withUnsafeBytes { Data($0) }, p256: other.withUnsafeBytes { Data($0) }, ownPoint: ownPoint()
        )
    }

    /// Secure hardware takes its time, and how long differs between devices.
    private func timed<Result>(_ what: StaticString, _ work: () throws -> Result) rethrows -> Result {
        let start = ContinuousClock.now
        defer { log.debug(what, .number(Int((ContinuousClock.now - start) / .milliseconds(1)))) }
        return try work()
    }

    private func ownPoint() throws -> Data {
        guard inHardware else { return try P256.KeyAgreement.PrivateKey(rawRepresentation: point).publicKey.x963Representation }
        return try SecureEnclave.P256.KeyAgreement.PrivateKey(dataRepresentation: point).publicKey.x963Representation
    }

    private static func access(_ when: CFString, _ flags: SecAccessControlCreateFlags) throws -> SecAccessControl {
        guard let access = SecAccessControlCreateWithFlags(nil, when, flags, nil) else {
            throw Keychain.Failure.other(errSecParam)
        }
        return access
    }
}

/// Lets the core prove to the owner's other devices that it runs on this one.
final class OwnSigner: DeviceSigner {
    private let keys: OwnKeys

    init(_ keys: OwnKeys) { self.keys = keys }

    func sign(message: Data) -> Data? { try? keys.sign(message) }
}
