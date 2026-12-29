import CoreImage
import SwiftUI
import XCTest

/// A camera must be able to read the pairing code whatever its dots are doing.
@MainActor
final class CodeDrawingTests: XCTestCase {
    // As long as a real code. The end differs, as it does from one code to the next.
    private let first = String(repeating: "BOUND-1:KQ7X", count: 16) + "ABCDEFG"
    private let second = String(repeating: "BOUND-1:ZW3M", count: 16) + "HIJKLMN"

    func testEveryPartOfTheWaveIsReadable() throws {
        let dots = try XCTUnwrap(Dots(first))
        XCTAssertEqual(dots.count, 49)
        XCTAssertEqual(try read(CodeDrawing(dots: dots)), first, "without motion")
        for moment in stride(from: 0, to: 3.27, by: 0.3) {
            XCTAssertEqual(try read(CodeDrawing(dots: dots, wave: moment)), first, "at \(moment) s")
        }
    }

    func testASweepNeverReadsAsAThirdCode() throws {
        let old = try XCTUnwrap(Dots(first)), new = try XCTUnwrap(Dots(second))
        for sweep in stride(from: 0, through: 1, by: 0.1) {
            let text = try read(CodeDrawing(dots: new, previous: old, sweep: sweep, wave: 1))
            XCTAssertTrue([nil, first, second].contains(text), "at \(sweep)")
            if sweep == 0 { XCTAssertEqual(text, first) }
        }
        XCTAssertEqual(try read(CodeDrawing(dots: new, previous: old, sweep: 1, wave: 1)), second)
    }

    private func read(_ drawing: CodeDrawing) throws -> String? {
        let renderer = ImageRenderer(
            content: Canvas { drawing.draw(in: $0, size: $1) }.frame(width: 288, height: 288).padding(16).background(.white)
        )
        renderer.scale = 2
        let image = CIImage(cgImage: try XCTUnwrap(renderer.cgImage))
        let detector = CIDetector(ofType: CIDetectorTypeQRCode, context: nil, options: [CIDetectorAccuracy: CIDetectorAccuracyHigh])
        return detector?.features(in: image).compactMap { ($0 as? CIQRCodeFeature)?.messageString }.first
    }
}
