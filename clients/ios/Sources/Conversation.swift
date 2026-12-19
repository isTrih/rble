import SwiftUI

struct Conversation: View {
    @Environment(Model.self) private var model
    let page: Timeline
    @State private var following = true
    @State private var navigating = false
    @State private var unread = false

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 20) {
                    if page.before != nil {
                        Button("更早的消息") {
                            if model.messageAction(["kind": "older"]) { following = false }
                        }
                            .font(.subheadline).frame(maxWidth: .infinity)
                    }
                    if page.messages.isEmpty {
                        ContentUnavailableView("还没有消息", systemImage: "bubble.left.and.bubble.right")
                            .padding(.vertical, 45)
                    }
                    ForEach(page.messages) { post in
                        MessageRow(post: post, access: page.access).id(post.id)
                    }
                    Color.clear.frame(height: 1).id("end")
                }
                .padding(.horizontal).padding(.top)
            }
            .defaultScrollAnchor(.bottom, for: .initialOffset)
            .defaultScrollAnchor(following ? .bottom : nil, for: .sizeChanges)
            .scrollDismissesKeyboard(.interactively)
            // Lazy rows can change their estimated height after a message arrives.
            // Only a scroll gesture should take the reader out of follow mode.
            .onScrollPhaseChange { _, phase, context in
                if phase == .idle && navigating {
                    track(context.geometry)
                }
                navigating = phase == .interacting || phase == .decelerating
            }
            .onScrollGeometryChange(for: Bool.self) { geo in
                Self.nearEnd(geo)
            } action: { _, atBottom in
                if navigating {
                    following = atBottom
                    if atBottom { unread = false }
                }
            }
            .onChange(of: page.messages.last?.id) { previous, _ in
                if following || page.messages.last?.author == model.account?.id {
                    jumpToEnd(proxy)
                } else if previous != nil { unread = true }
            }
            if !following {
                Button(unread ? "新消息" : "回到底部", systemImage: "arrow.down") {
                    jumpToEnd(proxy)
                }
                .buttonStyle(.glass).font(.subheadline)
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .trailing)
                .padding(.horizontal)
            }
        }
        if page.access.send { Composer() }
    }

    private static func nearEnd(_ geo: ScrollGeometry) -> Bool {
        geo.visibleRect.maxY >= geo.contentSize.height - 65
    }

    private func track(_ geo: ScrollGeometry) {
        following = Self.nearEnd(geo)
        if following { unread = false }
    }

    private func jumpToEnd(_ proxy: ScrollViewProxy) {
        following = true
        unread = false
        proxy.scrollTo("end", anchor: .bottom)
    }
}

struct MessageRow: View {
    @Environment(Model.self) private var model
    @Environment(\.openURL) private var openURL
    let post: Post
    let access: Timeline.Access
    var dismiss: (() -> Void)?
    @State private var withdrawing = false
    @State private var external: URL?

    private func rich(_ runs: [Post.Run]) -> Text {
        var result = Text("")
        for run in runs {
            var text = Glyphs.label(run.text)
            if let raw = run.url, let link = webLink(raw) {
                var label = AttributedString(run.text)
                label.link = link
                text = Text(label).underline()
            }
            if run.code == true { text = text.monospaced().foregroundStyle(Color.iris) }
            if run.quote == true { text = text.foregroundStyle(.secondary) }
            if run.bold == true { text = text.bold() }
            if run.italic == true { text = text.italic() }
            if run.strike == true { text = text.strikethrough() }
            result = Text("\(result)\(text)")
        }
        return result
    }

    var body: some View {
        let own = post.author == model.account?.id
        HStack(alignment: .top, spacing: 10) {
            if !own { Avatar(name: post.nickname, size: 36, asset: post.avatarAssetId) }
            VStack(alignment: own ? .trailing : .leading, spacing: 5) {
                HStack(spacing: 5) {
                    if post.pinned { Image(systemName: "pin.fill").foregroundStyle(Color.iris) }
                    if !own { Glyphs.label(post.nickname).fontWeight(.medium).lineLimit(1) }
                    Text(Date(timeIntervalSince1970: Double(post.createdAt)), style: .time)
                    if post.editedAt != nil { Text("已编辑") }
                }.font(.caption).foregroundStyle(.secondary)
                Nameplate(equipment: post.equipment)
                if let content = post.content {
                    VStack(alignment: .leading, spacing: 9) {
                        if let quote = post.quote {
                            Text("\(quote.nickname)  \(quote.summary ?? "消息已撤回")")
                                .font(.footnote).foregroundStyle(.secondary).lineLimit(2)
                                .padding(.leading, 8)
                                .overlay(alignment: .leading) { Capsule().fill(Color.iris).frame(width: 3) }
                        }
                        if !content.runs.isEmpty {
                            rich(content.runs)
                                .environment(\.openURL, OpenURLAction { url in
                                    external = webLink(url.absoluteString)
                                    return .handled
                                })
                        }
                        ForEach(content.attachments ?? [], id: \.self) { file in
                            MessageAttachment(file: file) { external = $0 }
                        }
                        if let card = content.card {
                            CardView(card: card) { raw in external = webLink(raw) }
                        }
                    }
                    .padding(.vertical, 10).padding(.horizontal, 13)
                    .background(own ? Color.softIris : Color(uiColor: .secondarySystemBackground),
                                in: .rect(cornerRadius: 17))
                    .contextMenu { actions(content, own: own) }
                    .accessibilityActions { actions(content, own: own) }
                } else {
                    Text("消息已撤回").font(.footnote).foregroundStyle(.tertiary)
                }
            }
            .frame(maxWidth: .infinity, alignment: own ? .trailing : .leading)
            .padding(own ? .leading : .trailing, 18)
        }
        .confirmationDialog("撤回这条消息？", isPresented: $withdrawing, titleVisibility: .visible) {
            Button("撤回", role: .destructive) {
                _ = model.messageAction(["kind": "withdraw", "id": post.id])
            }
        }
        .confirmationDialog("在浏览器中打开链接？", isPresented: Binding(
            get: { external != nil }, set: { if !$0 { external = nil } }
        ), titleVisibility: .visible, presenting: external) { url in
            Button("打开") { openURL(url) }
        } message: { url in
            Text(verbatim: url.absoluteString)
        }
    }

    @ViewBuilder private func actions(_ content: Post.Content, own: Bool) -> some View {
        if access.send && model.draft.pending == nil {
            Button("引用", systemImage: "arrowshape.turn.up.left") {
                if model.draft.editing != nil { model.draft = Draft() }
                model.draft.replyingTo = post.id
                model.draft.reference = post.summary
                dismiss?()
            }
            if own {
                Button("编辑", systemImage: "pencil") {
                    model.draft = Draft(text: content.text, editing: post.id, reference: "编辑消息", card: content.card,
                                        attachments: content.attachments ?? [])
                    dismiss?()
                }
            }
        }
        if access.pin {
            Button(post.pinned ? "取消置顶" : "频道置顶", systemImage: post.pinned ? "pin.slash" : "pin") {
                _ = model.messageAction(["kind": "pin", "id": post.id, "pinned": !post.pinned])
            }
        }
        if !content.text.isEmpty {
            Button("复制文本", systemImage: "doc.on.doc") {
                UIPasteboard.general.setItems([["public.utf8-plain-text": content.text]],
                                              options: [.localOnly: true, .expirationDate: Date.now.addingTimeInterval(300)])
            }
        }
        if own || access.moderate {
            Button("撤回", systemImage: "trash", role: .destructive) { withdrawing = true }
        }
    }
}

private struct CardView: View {
    let card: Card
    let open: (String) -> Void
    var body: some View {
        VStack(alignment: .leading, spacing: 9) {
            Glyphs.label(card.icon.isEmpty ? card.title : "\(card.icon)  \(card.title)").font(.headline)
            ForEach(Array(card.fields.enumerated()), id: \.offset) { _, field in
                LabeledContent { Glyphs.label(field.value) } label: { Glyphs.label(field.label) }
                    .font(.subheadline)
            }
            if let url = card.url {
                Divider()
                Button("查看链接", systemImage: "arrow.up.right.square") { open(url) }.font(.subheadline)
            }
        }.padding(13).background(.background, in: .rect(cornerRadius: 12))
    }
}

private struct Composer: View {
    @Environment(Model.self) private var model
    @State private var editingCard = false
    @State private var addingLink = false
    @State private var videoLink = false
    @State private var link = ""
    @FocusState private var focused: Bool

    var body: some View {
        @Bindable var state = model
        VStack(spacing: 6) {
            if !model.draft.reference.isEmpty {
                HStack {
                    Text(model.draft.reference).lineLimit(1).font(.caption)
                    Spacer()
                    Button("取消", systemImage: "xmark.circle.fill") {
                        if model.draft.editing != nil { model.draft = Draft() }
                        model.draft.replyingTo = nil
                        model.draft.reference = ""
                    }.labelStyle(.iconOnly)
                }.foregroundStyle(.secondary)
            }
            if !model.draft.attachments.isEmpty || model.files.uploading { DraftMedia() }
            if let card = model.draft.card {
                HStack {
                    Button(card.title, systemImage: "rectangle.on.rectangle") { editingCard = true }
                        .font(.subheadline).lineLimit(1)
                    Spacer()
                    Button("移除卡片", systemImage: "xmark.circle.fill") { model.draft.card = nil }
                        .labelStyle(.iconOnly)
                }
            }
            HStack(alignment: .bottom, spacing: 8) {
                Menu("添加内容", systemImage: "plus.circle") {
                    Button("卡片", systemImage: "rectangle.on.rectangle") { editingCard = true }
                    if model.timeline?.access.upload == true {
                        Button("图片链接", systemImage: "link") { videoLink = false; addingLink = true }
                            .disabled(!model.files.allowFile)
                        Button("视频链接", systemImage: "video") { videoLink = true; addingLink = true }
                            .disabled(!model.files.allowFile)
                    }
                }.font(.title2).frame(width: 34, height: 44)
                if model.files.enabled && model.timeline?.access.upload == true {
                    MediaPicker(avatar: false).font(.title3).frame(width: 34, height: 44)
                }
                TextField("发送消息", text: $state.draft.text, axis: .vertical)
                    .focused($focused).lineLimit(1...5)
                    .padding(.vertical, 10).padding(.horizontal, 15)
                    .background(Color(uiColor: .secondarySystemBackground), in: .rect(cornerRadius: 22))
                Button("发送", systemImage: "arrow.up.circle.fill") { model.submit() }
                    .font(.system(size: 32)).frame(width: 38, height: 42)
                    .disabled(!model.draft.valid || model.files.uploading)
            }.labelStyle(.iconOnly)
        }
        .padding(.horizontal, 12).padding(.vertical, 6)
        .disabled(model.draft.pending != nil)
        .onChange(of: model.draft.reference) { _, value in if !value.isEmpty { focused = true } }
        .alert(videoLink ? "添加视频链接" : "添加图片链接", isPresented: $addingLink) {
            TextField("https://…", text: $link).textInputAutocapitalization(.never).keyboardType(.URL)
            Button("取消", role: .cancel) { link = "" }
            Button("添加") { model.files.addLink(link, video: videoLink); link = "" }
        }
        .sheet(isPresented: $editingCard) { CardEditor(card: model.draft.card ?? Card()).privacyShield() }
    }
}

private struct CardEditor: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(Model.self) private var model
    @State var card: Card

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField("标题", text: $card.title)
                    TextField("图标 · 一个表情", text: $card.icon)
                    TextField("链接（可选）", text: Binding(get: { card.url ?? "" },
                               set: { card.url = $0.isEmpty ? nil : $0 }))
                        .keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                }
                Section("内容") {
                    ForEach(card.fields.indices, id: \.self) { i in
                        HStack {
                            TextField("名称", text: $card.fields[i].label).frame(maxWidth: 90)
                            Divider()
                            TextField("内容", text: $card.fields[i].value)
                        }
                    }.onDelete { card.fields.remove(atOffsets: $0) }
                    if card.fields.count < 8 {
                        Button("添加一行", systemImage: "plus") { card.fields.append(.init(label: "", value: "")) }
                    }
                }
                if !card.title.isEmpty {
                    Section("预览") { CardView(card: card) { _ in }.disabled(true) }
                }
            }
            .navigationTitle("消息卡片").navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("取消") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("完成") { model.draft.card = card; dismiss() }
                        .disabled(card.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ||
                                  card.icon.count > 1 || card.fields.contains(where: { $0.label.isEmpty }))
                }
            }
        }
    }
}
