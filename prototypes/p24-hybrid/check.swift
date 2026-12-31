import CryptoKit
import Foundation
let tool = CommandLine.arguments[1]
func hex(_ d: some Sequence<UInt8>) -> String { d.map { String(format: "%02x", $0) }.joined() }
func run(_ args: [String]) throws -> String {
    let p = Process(), out = Pipe(); p.executableURL = URL(filePath: tool); p.arguments = args; p.standardOutput = out
    try p.run(); let data = out.fileHandleForReading.readDataToEndOfFile(); p.waitUntilExit()
    guard p.terminationStatus == 0 else { fatalError("tool failed") }
    return String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
}
func bytes(_ s: String) -> Data { var d = Data(); var i = s.startIndex; while i < s.endIndex { let j = s.index(i, offsetBy: 2); d.append(UInt8(s[i..<j], radix: 16)!); i = j }; return d }
print("Secure Enclave here:", SecureEnclave.isAvailable)
var opened = 0
for _ in 0..<50 {
    let kem = try MLKEM768.PrivateKey(), point = P256.KeyAgreement.PrivateKey()
    let sealed = bytes(try run(["seal", hex(kem.publicKey.rawRepresentation + point.publicKey.x963Representation)]))
    let a = try kem.decapsulate(sealed.prefix(1088)).withUnsafeBytes { Data($0) }
    let b = try point.sharedSecretFromKeyAgreement(with: .init(x963Representation: Data(sealed[1088..<1153]))).withUnsafeBytes { Data($0) }
    if try run(["open", hex(a), hex(b), hex(point.publicKey.x963Representation), hex(sealed)]) == "opened" { opened += 1 }
}
print("opened \(opened) of 50")
func time(_ name: String, _ n: Int, _ f: () throws -> Void) rethrows { let c = ContinuousClock(), t = try c.measure { for _ in 0..<n { try f() } }; print(name, t / n) }
let sk = try MLDSA65.PrivateKey(), msg = Data(repeating: 7, count: 500), sig = try sk.signature(for: msg), k = try MLKEM768.PrivateKey()
print("ML-DSA-65 key", sk.publicKey.rawRepresentation.count, "signature", sig.count)
try time("software sign", 100) { _ = try sk.signature(for: msg) }
time("verify", 100) { _ = sk.publicKey.isValidSignature(sig, for: msg) }
let e = try k.publicKey.encapsulate(); try time("software decapsulate", 100) { _ = try k.decapsulate(e.encapsulated) }
if SecureEnclave.isAvailable {
    let s = try SecureEnclave.MLDSA65.PrivateKey(), m = try SecureEnclave.MLKEM768.PrivateKey(), e = try m.publicKey.encapsulate()
    try time("Secure Enclave sign", 20) { _ = try s.signature(for: msg) }
    try time("Secure Enclave decapsulate", 20) { _ = try m.decapsulate(e.encapsulated) }
}
