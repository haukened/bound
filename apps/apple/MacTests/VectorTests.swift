import XCTest
@testable import Bound

/// The device's own key is used in Swift, so Swift must open what the core seals for it. The rest of
/// `test-vectors` is checked in the core. `with-relay.sh` passes the files on.
final class VectorTests: XCTestCase {
    func testOpensWrappedFileKeys() throws {
        let cases = try cases("TRANSFER_VECTORS").filter { $0["valid"] as? Bool == true }
        XCTAssertFalse(cases.isEmpty)
        for one in cases {
            let keys = try keys(agreement: bytes(one, "agreement_private_key"))
            var (sealed, context) = try (bytes(one, "wrapped_key"), bytes(one, "preamble"))
            XCTAssertEqual(try keys.open(fileKey(sealed, context)), try bytes(one, "inner"))
            // Bound to another transfer, or altered.
            context[context.count - 1] ^= 1
            XCTAssertThrowsError(try keys.open(fileKey(sealed, context)))
            context[context.count - 1] ^= 1
            sealed[sealed.count - 1] ^= 1
            XCTAssertThrowsError(try keys.open(fileKey(sealed, context)))
        }
    }

    func testOpensOwnerSecrets() throws {
        let one = try XCTUnwrap(cases("SECRET_VECTORS").first { $0["sealed"] != nil })
        let sealed = try bytes(one, "sealed")
        let secret = SealedOwnerSecret(number: 1, encapsulatedKey: Data(sealed.prefix(65)), ciphertext: Data(sealed.dropFirst(65)))
        let keys = try keys(agreement: bytes(one, "agreement_private_key"))
        XCTAssertEqual(try keys.open(secret)?.bytes, try bytes(one, "secret"))

        // A thief may have put something else there. That mustn't stop this device.
        var damaged = secret
        damaged.ciphertext[0] ^= 1
        XCTAssertNil(try keys.open(damaged))
        damaged = secret
        damaged.encapsulatedKey = Data(count: 65)
        XCTAssertNil(try keys.open(damaged))
    }

    private func cases(_ name: String) throws -> [[String: Any]] {
        let text = try XCTUnwrap(ProcessInfo.processInfo.environment[name], "Run the tests with with-relay.sh")
        let file = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
        return try XCTUnwrap(file["cases"] as? [[String: Any]])
    }

    private func bytes(_ one: [String: Any], _ field: String) throws -> Data {
        let digits = Array(try XCTUnwrap(one[field] as? String))
        return try Data(stride(from: 0, to: digits.count, by: 2).map { try XCTUnwrap(UInt8(String(digits[$0..<$0 + 2]), radix: 16)) })
    }

    private func fileKey(_ sealed: Data, _ context: Data) -> SealedFileKey {
        SealedFileKey(
            transfer: Data(), sender: Data(), prekey: Data(),
            encapsulatedKey: Data(sealed.prefix(65)), ciphertext: Data(sealed.dropFirst(65)), context: context
        )
    }
    /// Keys as they're saved on a Mac without Secure Enclave. Its own can't be given a key.
    private func keys(agreement: Data) throws -> OwnKeys {
        let key = agreement.base64EncodedString()
        let saved = #"{"inHardware": false, "signing": "\#(key)", "agreement": "\#(key)", "admin": "\#(key)"}"#
        return try JSONDecoder().decode(OwnKeys.self, from: Data(saved.utf8))
    }
}
