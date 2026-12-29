import CoreImage.CIFilterBuiltins
import SwiftUI

/// One moment of the moving pairing code.
struct CodeDrawing {
    let dots: Dots
    /// The code that `dots` replaces.
    var previous: Dots?
    /// How much of the change from `previous` is done, from 0 to 1.
    var sweep = 1.0
    /// The time in seconds that places the wave, or `nil` for no wave.
    var wave: Double?

    func draw(in context: GraphicsContext, size: CGSize) {
        var context = context
        let count = dots.count
        let quiet = 2
        let unit = size.width / CGFloat(count + 2 * quiet)
        context.scaleBy(x: unit, y: unit)
        context.translateBy(x: CGFloat(quiet), y: CGFloat(quiet))

        let old = previous?.count == count ? previous : nil
        var path = Path()
        for y in 0..<count {
            for x in 0..<count {
                let isOn = dots[x, y], wasOn = old?[x, y] ?? isOn
                guard isOn || wasOn else { continue }
                let diagonal = Double(x + y)
                var width = 0.95
                if let time = wave {
                    let height = (1 - cos((time - diagonal * Self.waveDelay) / Self.wavePeriod * 2 * .pi)) / 2
                    width = 0.7 + 0.25 * height
                }
                if isOn != wasOn {
                    // The edge of the sweep is a tenth of its length wide.
                    let changed = min(max((sweep - 0.9 * diagonal / Double(2 * count)) / 0.1, 0), 1)
                    width *= isOn ? changed : 1 - changed
                }
                guard width > 0 else { continue }
                path.addEllipse(in: CGRect(x: Double(x) + (1 - width) / 2, y: Double(y) + (1 - width) / 2, width: width, height: width))
            }
        }
        let ink = GraphicsContext.Shading.color(Self.ink)
        context.fill(path, with: ink)
        for corner in [CGPoint.zero, CGPoint(x: count - 7, y: 0), CGPoint(x: 0, y: count - 7)] {
            let square = { (inset: CGFloat, radius: CGFloat) in
                Path(roundedRect: CGRect(origin: corner, size: CGSize(width: 7, height: 7)).insetBy(dx: inset, dy: inset), cornerRadius: radius)
            }
            // Rounder outer corners stop some readers from finding the code.
            context.fill(square(0, 0.3), with: ink)
            context.fill(square(1, 1.2), with: .color(.white))
            context.fill(square(2, 0.9), with: ink)
        }
    }

    private static let ink = Color(red: 0x0A / 255, green: 0x14 / 255, blue: 0x40 / 255)
    static let sweepLasts = 0.7
    private static let wavePeriod = 3.27
    private static let waveDelay = 0.0525
}

/// Which dots of a QR code are dark, without the three corner markers.
struct Dots {
    let count: Int
    private let dark: [Bool]

    init?(_ text: String) {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(text.utf8)
        filter.correctionLevel = "M"
        guard let image = filter.outputImage else { return nil }
        let size = Int(image.extent.width)
        var pixels = [UInt8](repeating: 0, count: size * size)
        // The system adds a margin one dot wide. Its first row is the top one.
        CIContext(options: [.workingColorSpace: NSNull(), .outputColorSpace: NSNull()])
            .render(image, toBitmap: &pixels, rowBytes: size, bounds: image.extent, format: .R8, colorSpace: nil)
        let count = size - 2
        self.count = count
        dark = (0..<count * count).map { index in
            let (x, y) = (index % count, index / count)
            let inMarker = (x < 7 && y < 7) || (x >= count - 7 && y < 7) || (x < 7 && y >= count - 7)
            return !inMarker && pixels[(y + 1) * size + x + 1] < 128
        }
    }

    subscript(x: Int, y: Int) -> Bool { dark[y * count + x] }
}
