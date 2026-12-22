import SwiftUI

struct MessageEditor: View {
    @Environment(Model.self) private var model
    var post = false
    @FocusState private var focused: Bool
    @State private var selection: TextSelection?
    @State private var formats = false

    private var span: Range<String.Index> {
        let text = model.draft.text
        if let selection, case .selection(let range) = selection.indices,
           (range.lowerBound == text.endIndex || text.indices.contains(range.lowerBound)),
           (range.upperBound == text.endIndex || text.indices.contains(range.upperBound)) { return range }
        return text.endIndex..<text.endIndex
    }

    private var mention: Range<String.Index>? {
        guard model.selected?.direct == false, span.isEmpty else { return nil }
        let prefix = model.draft.text[..<span.lowerBound]
        guard let start = prefix.lastIndex(of: "@") else { return nil }
        let tail = prefix[start...].dropFirst()
        guard tail.count <= 64, !tail.contains(where: { $0.isWhitespace || "{},，。、\u{2063}".contains($0) }) else { return nil }
        if start > prefix.startIndex {
            let previous = prefix[prefix.index(before: start)]
            if previous.isASCII && (previous.isLetter || previous.isNumber) { return nil }
        }
        return start..<span.lowerBound
    }

    private var term: String? {
        guard let mention else { return nil }
        return String(model.draft.text[mention].dropFirst())
    }

    private func replace(_ range: Range<String.Index>, with string: String, inset: Int = 0, length: Int = 0) {
        var text = model.draft.text
        let start = text.distance(from: text.startIndex, to: range.lowerBound)
        text.replaceSubrange(range, with: string)
        model.draft.text = text
        let offset = min(text.count, start + string.count - inset - length)
        let index = text.index(text.startIndex, offsetBy: max(0, offset))
        let end = text.index(index, offsetBy: length, limitedBy: text.endIndex) ?? text.endIndex
        selection = length == 0 ? TextSelection(insertionPoint: index) : TextSelection(range: index..<end)
        focused = true
    }

    private func wrap(_ mark: String, ending: String? = nil) {
        let range = span
        let selected = String(model.draft.text[range])
        let end = ending ?? mark
        replace(range, with: mark + selected + end, inset: end.count, length: selected.count)
    }

    private func quote() {
        let text = model.draft.text
        let start = text[..<span.lowerBound].lastIndex(of: "\n").map { text.index(after: $0) } ?? text.startIndex
        let range = start..<span.upperBound
        replace(range, with: "> " + text[range].replacingOccurrences(of: "\n", with: "\n> "))
    }

    private func choose(_ choice: MemberChoice) {
        guard let range = mention else { return }
        let alias = model.draft.bind(choice.name, to: choice.token)
        replace(range, with: alias + " ")
    }

    private var candidates: some View {
        let picker = model.recipients
        return ScrollView(.horizontal) {
            HStack(spacing: 8) {
                if picker.fetching { ProgressView() }
                else if picker.items.isEmpty { Text("没有可提及的成员").foregroundStyle(.secondary).font(.footnote) }
                ForEach(picker.items) { item in
                    Button { choose(item) } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Glyphs.label(item.name).font(.subheadline.weight(.semibold)).lineLimit(1)
                            Text(item.caption).font(.caption2).foregroundStyle(.secondary)
                        }.padding(.horizontal, 12).frame(minHeight: 44)
                            .background(Color.softIris, in: .rect(cornerRadius: 11))
                    }.buttonStyle(.plain)
                }
            }.frame(minHeight: 44)
        }.scrollIndicators(.hidden).frame(maxHeight: 54)
    }

    private var formatting: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 1) {
                if model.selected?.direct == false {
                    Button("提及", systemImage: "at") { replace(span, with: "@") }
                }
                Button("加粗", systemImage: "bold") { wrap("**") }
                Button("斜体", systemImage: "italic") { wrap("*") }
                Button("删除线", systemImage: "strikethrough") { wrap("~~") }
                Button("行内代码", systemImage: "chevron.left.forwardslash.chevron.right") { wrap("`") }
                Button("引用", systemImage: "text.quote") { quote() }
                Button("代码块", systemImage: "text.rectangle") { wrap("\n```\n", ending: "\n```\n") }
            }.labelStyle(.iconOnly).buttonStyle(EditorButton())
        }.scrollIndicators(.hidden).frame(height: 44)
    }

    var body: some View {
        @Bindable var state = model
        let prompt = post ? "正文" : model.timeline?.topic == nil ? "发送消息" : "回复帖子"
        VStack(alignment: .leading, spacing: 4) {
            if term != nil { candidates }
            if formats || post { formatting }
            HStack(alignment: .bottom, spacing: 0) {
                if !post && model.files.enabled && model.timeline?.access.upload == true {
                    MediaPicker(avatar: false).font(.title3).frame(width: 44, height: 44)
                }
                HStack(alignment: .bottom, spacing: 0) {
                    TextField(prompt, text: $state.draft.text, selection: $selection, axis: .vertical)
                        .emojiText()
                        .focused($focused).lineLimit(post ? 6...18 : 1...5)
                        .padding(.vertical, 11).padding(.leading, 14).padding(.trailing, post ? 14 : 2)
                    if !post {
                        Button { formats.toggle() } label: {
                            Text(verbatim: "Aa").font(.body.weight(.medium)).frame(width: 44, height: 44)
                                .contentShape(.rect)
                        }.tint(formats ? Color.iris : .secondary).accessibilityLabel("文本格式与提及")
                    }
                }.background(Color(uiColor: .secondarySystemBackground), in: .rect(cornerRadius: post ? 16 : 22))
                if !post {
                    Button("发送", systemImage: "arrow.up.circle.fill") { model.submit() }
                        .font(.system(size: 31)).frame(width: 44, height: 44)
                        .disabled(!model.draft.valid || model.files.uploading)
                }
            }.labelStyle(.iconOnly)
        }
        .onChange(of: model.draft.id) { _, _ in selection = nil }
        .onChange(of: model.composerRequest, initial: true) { _, request in
            guard !post, let request, request.draft == model.draft.id else { return }
            model.composerRequest = nil
            if let id = request.member {
                guard model.canMention(id) else { return }
                let alias = model.draft.bind(request.name, to: "@{member:\(id)}")
                replace(mention ?? span, with: alias + " ")
            } else {
                selection = TextSelection(insertionPoint: model.draft.text.endIndex)
                focused = true
            }
        }
        .onChange(of: model.submittedRevision) { _, _ in
            focused = false
            formats = false
        }
        .onChange(of: model.draft.reference, initial: true) { _, value in if !value.isEmpty { focused = true } }
        .onChange(of: term, initial: true) { _, term in
            if let term { model.recipients.search(term, inChannel: true) } else { model.recipients.clear() }
        }
    }
}

private struct EditorButton: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.frame(width: 42, height: 44)
            .background(configuration.isPressed ? Color.softIris : .clear, in: .rect(cornerRadius: 12))
            .contentShape(.rect)
    }
}
