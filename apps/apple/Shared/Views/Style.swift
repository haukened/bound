import SwiftUI

// Bound's look on Apple platforms: native text styles and behavior, with Bound's colors and shapes.

enum Space {
    static let small: CGFloat = 8
    static let medium: CGFloat = 16
    static let group: CGFloat = 24
    #if os(iOS)
    static let edge: CGFloat = 24
    static let button: CGFloat = 50
    static let field: CGFloat = 50
    static let row: CGFloat = 56
    static let badge: CGFloat = 96
    #else
    static let edge: CGFloat = 32
    static let button: CGFloat = 32
    static let field: CGFloat = 36
    static let row: CGFloat = 40
    static let badge: CGFloat = 72
    #endif
    static let corner: CGFloat = 12
    static let columnWidth: CGFloat = 560
}

/// A fully round button. Use one `main` button per screen.
struct BoundButtonStyle: ButtonStyle {
    /// `onWarning` is only for the full-screen warning.
    enum Kind { case main, soft, remove, onWarning }

    let kind: Kind
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.body.weight(.semibold))
            .multilineTextAlignment(.center)
            .padding(.horizontal, Space.medium)
            .padding(.vertical, 4)
            #if os(iOS)
            .frame(maxWidth: .infinity)
            #endif
            .frame(minHeight: Space.button)
            .foregroundStyle(colors.text)
            .background(colors.background, in: .capsule)
            .contentShape(.capsule)
            .opacity(!isEnabled ? 0.4 : configuration.isPressed ? 0.7 : 1)
    }

    private var colors: (text: Color, background: Color) {
        switch kind {
        case .main: (.white, .boundCobalt)
        case .soft: (.boundLink, .boundSoft)
        case .remove: (.boundRed, .boundSoft)
        case .onWarning: (.boundWarning, .white)
        }
    }
}

extension ButtonStyle where Self == BoundButtonStyle {
    static var boundMain: BoundButtonStyle { BoundButtonStyle(kind: .main) }
    static var boundSoft: BoundButtonStyle { BoundButtonStyle(kind: .soft) }
    static var boundRemove: BoundButtonStyle { BoundButtonStyle(kind: .remove) }
    static var boundOnWarning: BoundButtonStyle { BoundButtonStyle(kind: .onWarning) }
}

/// One screen: a title, one column of content, and its buttons. List the main button first. It's on
/// top on iPhone and rightmost on Mac.
struct Screen<Content: View, Buttons: View>: View {
    private let title: String?
    private let subtitle: String?
    private let symbol: String?
    private let content: Content
    private let buttons: Buttons

    init(
        _ title: String?, subtitle: String? = nil, symbol: String? = nil,
        @ViewBuilder content: () -> Content, @ViewBuilder buttons: () -> Buttons
    ) {
        self.title = title
        self.subtitle = subtitle
        self.symbol = symbol
        self.content = content()
        self.buttons = buttons()
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Space.group) {
                if let symbol {
                    Image(systemName: symbol)
                        .font(.system(size: Space.badge * 0.4))
                        .frame(width: Space.badge, height: Space.badge)
                        .background(Color.boundSoft, in: .circle)
                        .accessibilityHidden(true)
                }
                if let title {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(title).font(.title.bold()).accessibilityAddTraits(.isHeader)
                        if let subtitle { Text(subtitle).foregroundStyle(Color.boundTextSecondary) }
                    }
                }
                content
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .column()
            .padding(.vertical, Space.medium)
        }
        .scrollBounceBehavior(.basedOnSize)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            buttonStack
                .column()
                .padding(.top, Space.small)
                .padding(.bottom, bottomEdge)
                .background(Color.boundBackground)
        }
        .foregroundStyle(Color.boundText)
        .background(Color.boundBackground)
    }

    @ViewBuilder private var buttonStack: some View {
        #if os(iOS)
        VStack(spacing: Space.small) { buttons }
        #else
        HStack(spacing: Space.small) {
            Spacer(minLength: 0)
            Group(subviews: buttons) { ForEach($0.reversed()) { $0 } }
        }
        #endif
    }

    private var bottomEdge: CGFloat {
        #if os(iOS)
        Space.medium
        #else
        Space.edge
        #endif
    }
}

private extension View {
    func column() -> some View {
        padding(.horizontal, Space.edge).frame(maxWidth: Space.columnWidth).frame(maxWidth: .infinity)
    }
}

/// A group of rows.
struct Card<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) { content }
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color.boundCard, in: .rect(cornerRadius: Space.corner))
    }
}

/// A row in a card: a name, and below it a status if there is one.
struct Row<Trailing: View>: View {
    let title: String
    var detail: String?
    /// Goes at the end of the line, or below the title if the text is very large.
    var value: String?
    /// Whether tapping it removes something. The value says so, in red, or the title if there's no value.
    var removes = false
    /// Whether tapping it does what the value says.
    var acts = false
    var symbol: String?
    @ViewBuilder var trailing: Trailing
    @ScaledMetric private var symbolWidth: CGFloat = 24
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        HStack(spacing: Space.medium) {
            if let symbol {
                Image(systemName: symbol).foregroundStyle(Color.boundText).frame(width: symbolWidth).accessibilityHidden(true)
            }
            VStack(alignment: .leading, spacing: 4) {
                Text(title).font(.body.weight(.semibold)).foregroundStyle(removes && value == nil ? Color.boundRed : .boundText)
                if let detail { secondary(detail) }
                if let value, textSize.isAccessibilitySize { secondary(value, valueColor) }
            }
            Spacer(minLength: 0)
            if let value, !textSize.isAccessibilitySize { secondary(value, valueColor) }
            trailing
        }
        .padding(.horizontal, Space.medium)
        .padding(.vertical, Space.small)
        .frame(minHeight: Space.row)
        .contentShape(.rect)
    }

    private var valueColor: Color { removes ? .boundRed : acts ? .boundLink : .boundTextSecondary }

    private func secondary(_ text: String, _ color: Color = .boundTextSecondary) -> some View {
        Text(text).font(.subheadline).foregroundStyle(color)
    }
}

/// Whether something in a list is chosen.
struct SelectionMark: View {
    let selected: Bool

    var body: some View {
        Image(systemName: selected ? "checkmark.circle.fill" : "circle")
            .font(.title2)
            .foregroundStyle(selected ? Color.white : .boundTextSecondary, Color.boundCobalt)
            .accessibilityHidden(true)
    }
}

/// Marks a row that opens something.
struct Chevron: View {
    var body: some View {
        Image(systemName: "chevron.forward")
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(Color.boundTextSecondary)
            .accessibilityHidden(true)
    }
}

/// A text field with its label above and any problem below.
struct Field: View {
    let label: String
    @Binding var text: String
    var problem: String?
    /// More than one makes room for that many lines.
    var lines = 1
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: Space.small) {
            Text(label).font(.subheadline).foregroundStyle(Color.boundTextSecondary).accessibilityHidden(true)
            TextField(label, text: $text, prompt: Text(verbatim: ""), axis: lines > 1 ? .vertical : .horizontal)
                .lineLimit(lines, reservesSpace: lines > 1)
                // An empty prompt also empties the spoken label, so it's set again.
                .accessibilityLabel(problem.map { "\(label), \($0)" } ?? label)
                .textFieldStyle(.plain)
                .font(.body)
                .focused($focused)
                .padding(.horizontal, Space.medium)
                .padding(.vertical, lines > 1 ? Space.small : 0)
                .frame(minHeight: Space.field)
                .contentShape(.rect)
                .onTapGesture { focused = true }
                .overlay {
                    RoundedRectangle(cornerRadius: Space.corner)
                        .strokeBorder(border, lineWidth: focused || problem != nil ? 2 : 1)
                }
            if let problem { Text(problem).font(.subheadline).foregroundStyle(Color.boundRed) }
        }
    }

    private var border: Color {
        problem != nil ? .boundRed : focused ? .boundLink : .boundFieldBorder
    }
}
