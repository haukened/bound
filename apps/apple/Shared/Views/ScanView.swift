#if os(iOS)
import AVFoundation
import SwiftUI

/// The camera, which goes on by itself when it sees one of Bound's codes.
struct ScanView<Cancel: View>: View {
    let title: String
    /// Where the code is, for VoiceOver.
    let place: String
    /// What to know before using it.
    var note: String?
    /// Returns whether to stop.
    let found: (String) -> Bool
    let enterCode: () -> Void
    /// Offers to show a code instead.
    var showCode: (() -> Void)?
    @ViewBuilder let cancel: Cancel
    @Environment(\.openURL) private var openURL
    @Environment(\.dynamicTypeSize) private var textSize
    @State private var allowed: Bool?

    var body: some View {
        Screen(allowed == false ? "Camera is off" : title) {
            if allowed != false {
                Group {
                    if allowed == true { Camera(found: found) } else { Color.clear }
                }
                .frame(height: height)
                .background(Color(red: 0x2A / 255, green: 0x2F / 255, blue: 0x3D / 255))
                .clipShape(.rect(cornerRadius: Space.corner))
                .accessibilityElement()
                .accessibilityLabel("Camera. Point it at the code \(place).")
            }
            if let note { Text(note) }
        } buttons: {
            if allowed == false {
                Button("Settings") { openURL(URL(string: UIApplication.openSettingsURLString)!) }.buttonStyle(.boundMain)
            }
            if let showCode { Button("Show my code", action: showCode).buttonStyle(.boundSoft) }
            Button("Enter code") { enterCode() }.buttonStyle(.boundSoft)
            cancel
        }
        .task { allowed = await AVCaptureDevice.requestAccess(for: .video) }
        #if DEBUG
        .task(id: allowed) { if allowed == true { await ScannedInTest.useOnce(found) } }
        #endif
    }

    /// Leaves room for the note, which nobody would scroll to.
    private var height: CGFloat { note == nil ? 440 : textSize.isAccessibilitySize ? 200 : 320 }
}

#if DEBUG
/// The simulator has no camera, so a test says what it sees.
@MainActor
private enum ScannedInTest {
    private static var text = ProcessInfo.processInfo.environment["BOUND_TEST_SCAN"]

    static func useOnce(_ found: (String) -> Bool) async {
        while let seen = text, !Task.isCancelled {
            try? await Task.sleep(for: .seconds(2))
            if !Task.isCancelled, found(seen) { text = nil }
        }
    }
}
#endif

private struct Camera: UIViewRepresentable {
    /// Returns whether to stop.
    let found: (String) -> Bool

    func makeCoordinator() -> Reader { Reader(found: found) }

    func makeUIView(context: Context) -> Preview {
        let view = Preview()
        view.preview.videoGravity = .resizeAspectFill
        view.preview.session = context.coordinator.session
        context.coordinator.start()
        return view
    }

    func updateUIView(_ view: Preview, context: Context) {}

    static func dismantleUIView(_ view: Preview, coordinator: Reader) { coordinator.stop() }

    final class Preview: UIView {
        override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }
        var preview: AVCaptureVideoPreviewLayer { layer as! AVCaptureVideoPreviewLayer }
    }

    /// `session` is only used on `queue` once started, because starting and stopping block.
    final class Reader: NSObject, AVCaptureMetadataOutputObjectsDelegate, @unchecked Sendable {
        let session = AVCaptureSession()
        private let queue = DispatchQueue(label: "us.hauken.bound.camera")
        private let found: (String) -> Bool

        init(found: @escaping (String) -> Bool) { self.found = found }

        @MainActor func start() {
            guard let camera = AVCaptureDevice.default(for: .video), let input = try? AVCaptureDeviceInput(device: camera) else { return }
            let output = AVCaptureMetadataOutput()
            guard session.canAddInput(input), session.canAddOutput(output) else { return }
            session.addInput(input)
            session.addOutput(output)
            output.setMetadataObjectsDelegate(self, queue: .main)
            output.metadataObjectTypes = [.qr]
            queue.async { [self] in session.startRunning() }
        }

        func stop() {
            queue.async { [self] in session.stopRunning() }
        }

        func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput objects: [AVMetadataObject], from connection: AVCaptureConnection) {
            for case let code as AVMetadataMachineReadableCodeObject in objects {
                if let text = code.stringValue, found(text) {
                    stop()
                    return
                }
            }
        }
    }
}
#endif
