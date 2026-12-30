// Checks the signatures of Mac updates the way the app will, with the public key from the app and Apple's
// cryptography instead of the tool that signed. release.sh runs it.
//
// swift check-update.swift <public key> <appcast.xml> [<build> <zip> <address of the zip> <channel or "">]
import CryptoKit
import Foundation

func fail(_ what: String) -> Never {
    FileHandle.standardError.write(Data((what + "\n").utf8))
    exit(1)
}

let arguments = CommandLine.arguments
guard arguments.count == 3 || arguments.count == 7 else { fail("Wrong arguments") }
guard let bytes = Data(base64Encoded: arguments[1]), let key = try? Curve25519.Signing.PublicKey(rawRepresentation: bytes) else {
    fail("The app has no valid public key for updates")
}
func isSigned(_ data: Data, _ signature: String?) -> Bool {
    signature.flatMap { Data(base64Encoded: $0) }.map { key.isValidSignature($0, for: data) } ?? false
}

// Sparkle signs everything before its last comment.
let list = try Data(contentsOf: URL(filePath: arguments[2]))
guard let comment = list.range(of: Data("<!-- sparkle-signatures:\n".utf8), options: .backwards) else { fail("The list isn't signed") }
let content = list[..<comment.lowerBound]
let values = Dictionary(
    String(decoding: list[comment.upperBound...], as: UTF8.self).split(separator: "\n").compactMap { line -> (String, String)? in
        let parts = line.split(separator: ":", maxSplits: 1)
        return parts.count == 2 ? (String(parts[0]), parts[1].trimmingCharacters(in: .whitespaces)) : nil
    }, uniquingKeysWith: { first, _ in first })
guard values["length"] == String(content.count), isSigned(Data(content), values["edSignature"]) else { fail("The list's signature is wrong") }

let document = try XMLDocument(data: Data(content))
guard arguments.count == 7 else { exit(0) }
let (build, zip, address, channel) = (arguments[3], try Data(contentsOf: URL(filePath: arguments[4])), arguments[5], arguments[6])
let items = try document.nodes(forXPath: "/rss/channel/item").compactMap { $0 as? XMLElement }
func text(_ name: String, in item: XMLElement) -> String { item.elements(forName: name).first?.stringValue ?? "" }
let matching = items.filter { text("sparkle:version", in: $0) == build }
guard matching.count == 1, let item = matching.first, let file = item.elements(forName: "enclosure").first else {
    fail("The list should have build \(build) once")
}
guard text("sparkle:channel", in: item) == channel else { fail("Build \(build) is in the wrong channel") }
guard file.attribute(forName: "url")?.stringValue == address else { fail("Build \(build) has the wrong address") }
guard file.attribute(forName: "length")?.stringValue == String(zip.count) else { fail("Build \(build) has the wrong size") }
guard isSigned(zip, file.attribute(forName: "sparkle:edSignature")?.stringValue) else { fail("The signature of build \(build) is wrong") }
