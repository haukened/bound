import CryptoKit
import Foundation
import LocalAuthentication

/// This device's three private keys. They are in Secure Enclave wherever there is one, and then
/// `blobs` are useless on any other device.
struct OwnKeys: Codable, Sendable {
    private let inHardware: Bool
    private let signing: Data
    private let agreement: Data
    private let admin: Data

    /// Makes new keys. The admin key works only after Face ID, Touch ID or the passcode.
    static func make() throws -> OwnKeys {
        guard SecureEnclave.isAvailable else {
            return OwnKeys(
                inHardware: false,
                signing: P256.Signing.PrivateKey().rawRepresentation,
                agreement: P256.KeyAgreement.PrivateKey().rawRepresentation,
                admin: P256.Signing.PrivateKey().rawRepresentation
            )
        }
        let background = try access(kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly, .privateKeyUsage)
        let present = try canCheckPresence
            ? access(kSecAttrAccessibleWhenUnlockedThisDeviceOnly, [.privateKeyUsage, .userPresence]) : background
        return try OwnKeys(
            inHardware: true,
            signing: SecureEnclave.P256.Signing.PrivateKey(accessControl: background).dataRepresentation,
            agreement: SecureEnclave.P256.KeyAgreement.PrivateKey(accessControl: background).dataRepresentation,
            admin: SecureEnclave.P256.Signing.PrivateKey(accessControl: present).dataRepresentation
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
                signing: P256.Signing.PrivateKey(rawRepresentation: signing).publicKey.x963Representation,
                agreement: P256.KeyAgreement.PrivateKey(rawRepresentation: agreement).publicKey.x963Representation,
                admin: P256.Signing.PrivateKey(rawRepresentation: admin).publicKey.x963Representation,
                inHardware: false
            )
        }
        return try DeviceKeys(
            signing: SecureEnclave.P256.Signing.PrivateKey(dataRepresentation: signing).publicKey.x963Representation,
            agreement: SecureEnclave.P256.KeyAgreement.PrivateKey(dataRepresentation: agreement).publicKey.x963Representation,
            admin: SecureEnclave.P256.Signing.PrivateKey(dataRepresentation: admin).publicKey.x963Representation,
            inHardware: true
        )
    }

    /// Signs a change to the owner's devices. `context` must already be confirmed by the owner.
    /// Secure Enclave checks that itself. For software keys, only this app does.
    func signChange(_ bytes: Data, confirmed context: LAContext) throws -> Data {
        guard inHardware else {
            return try P256.Signing.PrivateKey(rawRepresentation: admin).signature(for: bytes).rawRepresentation
        }
        let key = try SecureEnclave.P256.Signing.PrivateKey(dataRepresentation: admin, authenticationContext: context)
        return try key.signature(for: bytes).rawRepresentation
    }

    /// Signs with the key that works in the background. It never signs changes to the owner's devices.
    func sign(_ message: Data) throws -> Data {
        guard inHardware else {
            return try P256.Signing.PrivateKey(rawRepresentation: signing).signature(for: message).rawRepresentation
        }
        return try SecureEnclave.P256.Signing.PrivateKey(dataRepresentation: signing).signature(for: message).rawRepresentation
    }

    /// Opens an owner secret that another device sealed for this one.
    /// Returns nothing if it isn't a secret for this device. Throws if the hardware refuses, as it may be
    /// locked.
    func open(_ secret: SealedOwnerSecret) throws -> NewSecret? {
        guard (try? P256.KeyAgreement.PublicKey(x963Representation: secret.encapsulatedKey)) != nil else { return nil }
        do {
            let bytes = try open(secret.ciphertext, share: secret.encapsulatedKey, info: Data("bound/v1/owner-secrets".utf8))
            return bytes.count == 32 ? NewSecret(number: secret.number, bytes: bytes) : nil
        } catch CryptoKitError.authenticationFailure {
            return nil
        }
    }

    /// Opens the outer seal of a file key.
    func open(_ key: SealedFileKey) throws -> Data {
        try open(key.ciphertext, share: key.encapsulatedKey, info: Data("bound/v1/transfer/device".utf8), context: key.context)
    }

    /// Opens the key of a note that a person's device left. It's sealed for each of the owner's devices, and
    /// the others can't be told apart from it. Returns nothing if none is for this one.
    func open(_ keys: [SealedNoteKey], context: Data) throws -> Data? {
        for key in keys where (try? P256.KeyAgreement.PublicKey(x963Representation: key.encapsulatedKey)) != nil {
            do { return try open(key.ciphertext, share: key.encapsulatedKey, info: Data("bound/v1/person/note".utf8), context: context) } catch CryptoKitError.authenticationFailure {}
        }
        return nil
    }

    private func open(_ sealed: Data, share: Data, info: Data, context: Data = Data()) throws -> Data {
        let suite = HPKE.Ciphersuite.P256_SHA256_AES_GCM_256
        var recipient = if inHardware {
            try HPKE.Recipient(
                privateKey: SecureEnclave.P256.KeyAgreement.PrivateKey(dataRepresentation: agreement),
                ciphersuite: suite, info: info, encapsulatedKey: share
            )
        } else {
            try HPKE.Recipient(
                privateKey: P256.KeyAgreement.PrivateKey(rawRepresentation: agreement),
                ciphersuite: suite, info: info, encapsulatedKey: share
            )
        }
        return try recipient.open(sealed, authenticating: context)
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
