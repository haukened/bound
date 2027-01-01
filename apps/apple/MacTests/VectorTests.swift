import CryptoKit
import XCTest
@testable import Bound

/// The device's own key is used in Swift, so Swift must open what the core seals for it. Bluetooth is in
/// Swift too. The rest of `test-vectors` is checked in the core. `with-relay.sh` passes the files on.
final class VectorTests: XCTestCase {
    func testOpensWrappedFileKeys() throws {
        let cases = try cases("TRANSFER_VECTORS").filter { $0["valid"] as? Bool == true }
        XCTAssertFalse(cases.isEmpty)
        for one in cases {
            let keys = try keys(one)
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
        let one = try XCTUnwrap(cases("SECRET_VECTORS").first { $0["sealed"] is String })
        let sealed = try bytes(one, "sealed")
        let secret = SealedOwnerSecret(number: 1, encapsulatedKey: Data(sealed.prefix(shareLength)), ciphertext: Data(sealed.dropFirst(shareLength)))
        let keys = try keys(one)
        XCTAssertEqual(try keys.open(secret)?.bytes, try bytes(one, "secret"))

        // A thief may have put something else there. That mustn't stop this device.
        var damaged = secret
        damaged.ciphertext[0] ^= 1
        XCTAssertNil(try keys.open(damaged))
        damaged = secret
        damaged.encapsulatedKey = Data(count: shareLength)
        XCTAssertNil(try keys.open(damaged))
    }

    func testReadsPiecesOfAStream() throws {
        let kinds: [String: Piece.Kind] = ["begin": .begin, "bytes": .bytes, "end": .end, "room": .room]
        let cases = try cases("PIECE_VECTORS")
        XCTAssertFalse(cases.isEmpty)
        for one in cases {
            let value = try bytes(one, "value")
            // Part of other data, whose first index isn't 0.
            let piece = Piece((Data([9]) + value).dropFirst())
            guard one["valid"] as? Bool == true else {
                XCTAssertNil(piece, "\(one)")
                continue
            }
            let expected = try Piece(
                kind: XCTUnwrap(kinds[one["kind"] as? String ?? ""]), stream: XCTUnwrap(one["stream"] as? UInt8),
                number: XCTUnwrap(one["number"] as? UInt8), bytes: bytes(one, "bytes")
            )
            XCTAssertEqual(piece, expected)
            XCTAssertEqual(expected.value, value)
        }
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
            encapsulatedKey: Data(sealed.prefix(shareLength)), ciphertext: Data(sealed.dropFirst(shareLength)), context: context
        )
    }

    /// An ML-KEM-768 share, then a P-256 point.
    private let shareLength = 1088 + 65

    /// Keys as they're saved on a Mac without Secure Enclave. Its own can't be given a key.
    private func keys(_ one: [String: Any]) throws -> OwnKeys {
        let mlKem = try MLKEM768.PrivateKey(seedRepresentation: bytes(one, "agreement_ml_kem_seed"), publicKey: nil).integrityCheckedRepresentation
        let point = try bytes(one, "agreement_p256_private_key")
        let saved = #"{"inHardware": false, "signing": "", "admin": "", "mlKem": "\#(mlKem.base64EncodedString())", "point": "\#(point.base64EncodedString())"}"#
        return try JSONDecoder().decode(OwnKeys.self, from: Data(saved.utf8))
    }
}
