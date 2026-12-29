import PDFKit
import SwiftUI

/// The page to print. It's always black on white.
private struct RecoverySheet: View {
    let words: [String]
    let identityID: Data

    var body: some View {
        VStack(alignment: .leading, spacing: 24) {
            Text("Bound recovery key").font(.system(size: 28, weight: .bold))
            Text("Anyone with these words can control your devices in Bound. Keep this page somewhere safe.")
                .font(.system(size: 14))
            HStack(alignment: .top, spacing: 24) {
                ForEach(0..<3, id: \.self) { column in
                    VStack(alignment: .leading, spacing: 12) {
                        ForEach(column * 8..<column * 8 + 8, id: \.self) { index in
                            HStack(spacing: 8) {
                                Text("\(index + 1)").monospacedDigit().frame(width: 28, alignment: .trailing)
                                Text(words[index]).fontWeight(.semibold)
                            }
                            .font(.system(size: 18))
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            VStack(alignment: .leading, spacing: 4) {
                Text("Identity ID").font(.system(size: 12))
                Text(grouped(identityID)).font(.system(size: 12, design: .monospaced))
            }
            Spacer()
        }
        .foregroundStyle(.black)
        .padding(54)
        .frame(width: page.width, height: page.height)
        .background(.white)
        .environment(\.colorScheme, .light)
    }
}

/// The page to print after adding a relay. The words alone don't say where the relay is.
private struct RelaySheet: View {
    let address: String
    let identityID: Data

    var body: some View {
        VStack(alignment: .leading, spacing: 24) {
            Text("Bound relay").font(.system(size: 28, weight: .bold))
            Text("If you lose all your devices, you need this address and your recovery key. Keep both somewhere safe.")
                .font(.system(size: 14))
            Text(address).font(.system(size: 18, weight: .semibold))
            VStack(alignment: .leading, spacing: 4) {
                Text("Identity ID").font(.system(size: 12))
                Text(grouped(identityID)).font(.system(size: 12, design: .monospaced))
            }
            Spacer()
        }
        .foregroundStyle(.black)
        .padding(54)
        .frame(width: page.width, height: page.height, alignment: .topLeading)
        .background(.white)
        .environment(\.colorScheme, .light)
    }
}

private func grouped(_ id: Data) -> String {
    let digits = id.map { String(format: "%02x", $0) }.joined()
    return stride(from: 0, to: digits.count, by: 4).map { start in
        String(digits.dropFirst(start).prefix(4))
    }.joined(separator: " ")
}

/// Fits both A4 and US Letter.
private let page = CGSize(width: 595, height: 792)

@MainActor
func printRecoverySheet(words: [String], identityID: Data) {
    print(recoverySheetPDF(words: words, identityID: identityID), as: "Bound recovery key")
}

@MainActor
func printRelaySheet(address: String, identityID: Data) {
    print(pdf(of: RelaySheet(address: address, identityID: identityID)), as: "Bound relay")
}

/// Opens the system's print dialog. The page is never written to a file by Bound.
@MainActor
private func print(_ data: Data?, as job: String) {
    guard let data else { return }
    #if os(iOS)
    let info = UIPrintInfo.printInfo()
    info.jobName = job
    let controller = UIPrintInteractionController.shared
    controller.printInfo = info
    controller.printingItem = data
    controller.present(animated: true)
    #else
    guard let operation = PDFDocument(data: data)?.printOperation(for: .shared, scalingMode: .pageScaleToFit, autoRotate: true)
    else { return }
    operation.jobTitle = job
    if let window = NSApp.keyWindow {
        operation.runModal(for: window, delegate: nil, didRun: nil, contextInfo: nil)
    } else {
        operation.run()
    }
    #endif
}

@MainActor
func recoverySheetPDF(words: [String], identityID: Data) -> Data? {
    pdf(of: RecoverySheet(words: words, identityID: identityID))
}

@MainActor
private func pdf(of sheet: some View) -> Data? {
    let data = NSMutableData()
    var box = CGRect(origin: .zero, size: page)
    guard let consumer = CGDataConsumer(data: data), let context = CGContext(consumer: consumer, mediaBox: &box, nil)
    else { return nil }
    ImageRenderer(content: sheet).render { _, draw in
        context.beginPDFPage(nil)
        draw(context)
        context.endPDFPage()
    }
    context.closePDF()
    return data as Data
}
