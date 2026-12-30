import SwiftUI

/// The pairing code: a QR code of round dots with a wave running through them. Each new code
/// sweeps in from the top left.
struct MovingCode: View {
    let text: String
    let since: Date

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var shown: Dots?
    @State private var previous: Dots?

    var body: some View {
        // Read here, as SwiftUI doesn't see a read inside the canvas and would leave the first code blank.
        let (shown, previous) = (shown, previous)
        TimelineView(.animation(minimumInterval: 1 / 30, paused: reduceMotion)) { timeline in
            Canvas { context, size in
                guard let shown else { return }
                let drawing = CodeDrawing(
                    dots: shown,
                    previous: previous,
                    sweep: reduceMotion ? 1 : timeline.date.timeIntervalSince(since) / CodeDrawing.sweepLasts,
                    wave: reduceMotion ? nil : timeline.date.timeIntervalSinceReferenceDate
                )
                drawing.draw(in: context, size: size)
            }
        }
        .frame(width: 288, height: 288)
        .padding(Space.medium)
        .background(.white, in: .rect(cornerRadius: Space.corner))
        .accessibilityElement()
        .accessibilityLabel("Pairing code, changing every 5 seconds")
        .accessibilityAddTraits(.isImage)
        .onChange(of: text, initial: true) {
            self.previous = self.shown
            self.shown = Dots(text)
        }
    }
}
