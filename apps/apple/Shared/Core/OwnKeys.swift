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
        #if targetEnvironment(simulator)
        // The simulator can't use a key that checks presence. The app still asks for it.
        let present = background
        #else
        let present = try access(kSecAttrAccessibleWhenUnlockedThisDeviceOnly, [.privateKeyUsage, .userPresence])
        #endif
        return try OwnKeys(
            inHardware: true,
            signing: SecureEnclave.P256.Signing.PrivateKey(accessControl: background).dataRepresentation,
            agreement: SecureEnclave.P256.KeyAgreement.PrivateKey(accessControl: background).dataRepresentation,
            admin: SecureEnclave.P256.Signing.PrivateKey(accessControl: present).dataRepresentation
        )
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

    private static func access(_ when: CFString, _ flags: SecAccessControlCreateFlags) throws -> SecAccessControl {
        guard let access = SecAccessControlCreateWithFlags(nil, when, flags, nil) else {
            throw Keychain.Failure.other(errSecParam)
        }
        return access
    }
}
