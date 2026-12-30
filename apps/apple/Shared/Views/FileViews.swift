import ImageIO
import SwiftUI
import UniformTypeIdentifiers

/// What a file looks like: its picture, or a symbol for its kind.
struct FilePicture: View {
    let path: String?
    let kind: String
    var size: CGFloat = 40

    var body: some View {
        Group {
            if let path, let picture = Image(jpegAt: path) {
                picture.resizable().scaledToFill()
            } else {
                Image(systemName: kind == "Photo" ? "photo" : kind == "Video" ? "film" : "doc")
                    .font(.system(size: size * 0.4))
                    .foregroundStyle(Color.boundText)
                    .frame(width: size, height: size)
                    .background(Color.boundSoft)
            }
        }
        .frame(width: size, height: size)
        .clipShape(.rect(cornerRadius: Space.corner))
        .accessibilityHidden(true)
    }
}

private extension Image {
    init?(jpegAt path: String) {
        // It may come from another device, so it's opened only as what it should be, and never large.
        guard let source = CGImageSourceCreateWithURL(URL(filePath: path) as CFURL, nil),
              CGImageSourceGetType(source) as String? == UTType.jpeg.identifier,
              let about = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = about[kCGImagePropertyPixelWidth] as? Int, let height = about[kCGImagePropertyPixelHeight] as? Int,
              max(width, height) <= 2048,
              let picture = CGImageSourceCreateImageAtIndex(source, 0, nil)
        else { return nil }
        self.init(decorative: picture, scale: 1)
    }
}

extension Image {
    init?(picture data: Data) {
        #if os(iOS)
        guard let image = UIImage(data: data) else { return nil }
        self.init(uiImage: image)
        #else
        guard let image = NSImage(data: data) else { return nil }
        self.init(nsImage: image)
        #endif
    }
}

/// The picture that a person sent along with a file. It may be anything, so it isn't even read until the
/// owner wants to see it.
struct CoveredPreview: View {
    let file: TransferInfo
    let path: String
    /// Whether to show what kind of file it is meanwhile.
    var hasCover = true
    /// The `key` of the file whose picture is shown, as another one can take its place here.
    @State private var shown: Data?

    var body: some View {
        if shown == file.key {
            FilePicture(path: path, kind: file.kind, size: 160)
                .accessibilityHidden(false).accessibilityElement().accessibilityLabel("Preview").accessibilityAddTraits(.isImage)
        } else {
            if hasCover { FilePicture(path: nil, kind: file.kind, size: 160) }
            Button("Show preview") { shown = file.key }.buttonStyle(.boundSoft)
        }
    }
}

/// How far a file is.
struct ProgressLine: View {
    let part: Double
    let label: String
    var height: CGFloat = 8

    var body: some View {
        Capsule().fill(Color.boundSoft)
            .overlay(alignment: .leading) {
                GeometryReader { Capsule().fill(Color.boundCobalt).frame(width: max(height, $0.size.width * min(1, part))) }
            }
            .frame(height: height)
            .accessibilityElement()
            .accessibilityLabel(label)
            .accessibilityValue(Text(part, format: .percent.precision(.fractionLength(0))))
    }
}

/// One file in a list: its name, where it is, and the device.
struct FileRow<Trailing: View>: View {
    let file: TransferInfo
    /// Whether to say who's on the other side, if it isn't clear from elsewhere.
    var showsName = true
    /// Replaces the usual status.
    var detail: String?
    var isProblem = false
    @ViewBuilder var trailing: Trailing
    @Environment(AppModel.self) private var model
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        let status = detail ?? model.status(of: file)
        let part = isProblem ? nil : model.files.part(of: file)
        HStack(spacing: Space.medium) {
            FilePicture(path: file.thumbnail, kind: file.kind)
            VStack(alignment: .leading, spacing: 4) {
                Text(file.name).font(.body.weight(.semibold)).lineLimit(textSize.isAccessibilitySize ? 3 : 1).truncationMode(.middle)
                Text(status).font(.subheadline).foregroundStyle(file.hasFailed || isProblem ? Color.boundRed : .boundTextSecondary)
                if textSize.isAccessibilitySize, detail == nil { name }
                #if os(iOS)
                if let part { ProgressLine(part: part, label: status, height: 6) }
                #endif
            }
            Spacer(minLength: 0)
            #if os(macOS)
            if let part { ProgressLine(part: part, label: status, height: 6).frame(width: 72) }
            #endif
            // A long name leaves room for the file's.
            if !textSize.isAccessibilitySize, detail == nil {
                name.lineLimit(1).truncationMode(.middle).frame(maxWidth: 112, alignment: .trailing).fixedSize(horizontal: true, vertical: false)
            }
            if Trailing.self != EmptyView.self { HStack(spacing: Space.small) { trailing } }
        }
        .padding(.horizontal, Space.medium)
        .padding(.vertical, Space.small)
        .frame(minHeight: Space.row)
        .contentShape(.rect)
        // Buttons stay separate.
        .accessibilityElement(children: Trailing.self == EmptyView.self ? .combine : .contain)
    }

    @ViewBuilder private var name: some View {
        if showsName { Text(model.name(of: file)).font(.subheadline).foregroundStyle(Color.boundTextSecondary) }
    }
}

extension String {
    /// "photo", but still "PDF"
    var lowercasedUnlessShort: String { self == uppercased() ? self : lowercased() }
}

extension TransferInfo {
    /// Where its preview is, if there's one to ask for. Files that aren't pictures only have their type and size.
    var coveredPreview: String? { kind == "Photo" || kind == "Video" ? preview : nil }
}

extension FilesModel {
    /// How much of a file has moved, from 0 to 1, while it does.
    func part(of file: TransferInfo) -> Double? {
        guard !file.status.isOver, let bytes = moved[file.id] else { return nil }
        return file.size == 0 ? 1 : Double(bytes) / Double(file.size)
    }
}

extension Identity {
    /// What a device is called, even one that isn't there any more.
    func name(of device: Data) -> String {
        devices().first { $0.id == device }?.shownName ?? "Removed device"
    }
}

extension View {
    /// Says what didn't work with a file.
    func filesProblem(_ files: FilesModel) -> some View {
        alert(
            files.problem?.title ?? "",
            isPresented: Binding(get: { files.problem != nil }, set: { if !$0 { files.problem = nil } }), presenting: files.problem
        ) { _ in
            Button("OK") {}
        } message: { problem in
            if let detail = problem.detail { Text(detail) }
        }
    }
}
