import CoreText
import SwiftUI

/// Keep native text metrics, selection, input methods and Dynamic Type.
/// Only unsupported characters fall through to the bundled color face.
private struct EmojiText: ViewModifier {
    @ScaledMetric(relativeTo: .body) var size: CGFloat = 17

    func body(content: Content) -> some View {
        content.font(Glyphs.body(size: size))
    }
}

extension View {
    func emojiText() -> some View { modifier(EmojiText()) }
}

enum Glyphs {
    private static let name = "TossFaceFontMac"

    static func body(size: CGFloat) -> Font {
        guard let system = CTFontCreateUIFontForLanguage(.system, size, nil) else { return .body }
        let emoji = CTFontDescriptorCreateWithNameAndSize(name as CFString, 0)
        let cascade = CTFontDescriptorCreateWithAttributes([kCTFontCascadeListAttribute: [emoji]] as CFDictionary)
        return Font(CTFontCreateCopyWithAttributes(system, size, nil, cascade))
    }

    // For mixed labels select the face by grapheme, including flags and ZWJ.
    // Preserve ordinary digits, punctuation and explicit text presentation.
    static func label(_ value: String) -> Text {
        var output = AttributedString()
        var start = value.startIndex
        for index in value.indices {
            let scalars = value[index].unicodeScalars
            guard !scalars.contains(where: { $0.value == 0xfe0e }),
                  scalars.contains(where: { $0.properties.isEmojiPresentation || $0.value == 0xfe0f }) else { continue }
            output.append(AttributedString(value[start..<index]))
            var cluster = AttributedString(String(value[index]))
            cluster.font = Font.custom(name, size: 17, relativeTo: .body)
            output.append(cluster)
            start = value.index(after: index)
        }
        if start == value.startIndex { return Text(verbatim: value) }
        output.append(AttributedString(value[start...]))
        return Text(output)
    }
}
