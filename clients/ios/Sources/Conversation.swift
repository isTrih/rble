import SwiftUI

struct Conversation: View {
    @Environment(Model.self) private var model
    let page: Timeline
    @State private var following = true
    @State private var navigating = false
    @State private var unread = false
    @State private var bottomVisible = false
    private var topic: Bool { page.topic != nil }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: topic ? 12 : 20) {
                    if let first = page.messages.first, topic && first.floor == 1 {
                        MessageRow(post: first, access: page.access).id(first.id)
                        HStack {
                            Text("全部回复").font(.headline)
                            Text("\(page.topic?.replies ?? 0)").font(.subheadline).foregroundStyle(.secondary)
                            Spacer()
                        }.padding(.top, 8)
                    }
                    if page.before != nil {
                        Button(topic ? "加载更早的楼层" : "更早的消息") {
                            if model.messageAction(["kind": "older"]) { following = false }
                        }
                            .font(.subheadline).frame(maxWidth: .infinity)
                    }
                    if page.messages.isEmpty {
                        ContentUnavailableView("还没有消息", systemImage: "bubble.left.and.bubble.right")
                            .padding(.vertical, 45)
                    }
                    ForEach(page.messages.dropFirst(topic && page.messages.first?.floor == 1 ? 1 : 0)) { post in
                        MessageRow(post: post, access: page.access).id(post.id)
                    }
                    Color.clear.frame(height: 1).id("end")
                        .onScrollVisibilityChange { bottomVisible = $0 }
                }
                .padding(.horizontal).padding(.top)
            }
            .background(topic ? Color(uiColor: .systemGroupedBackground) : .clear)
            .defaultScrollAnchor(topic ? .top : .bottom, for: .initialOffset)
            .defaultScrollAnchor(!topic && following ? .bottom : nil, for: .sizeChanges)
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
            .task(id: bottomVisible && !model.protected ? page.messages.last?.id : nil) {
                guard bottomVisible, !model.protected, let id = page.messages.last?.id else { return }
                try? await Task.sleep(for: .milliseconds(350))
                if !Task.isCancelled { _ = model.messageAction(["kind": "seen", "id": id]) }
            }
            .onChange(of: page.messages.last?.id) { previous, _ in
                if !topic && following || page.messages.last?.author == model.account?.id {
                    jumpToEnd(proxy)
                } else if previous != nil { unread = true }
            }
            if topic ? unread : !following {
                Button(unread ? (topic ? "新回复" : "新消息") : "回到底部", systemImage: "arrow.down") {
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
    @State private var newThread = false
    @State private var threadTitle = ""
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
            if run.mention != nil { text = text.foregroundStyle(Color.iris).bold() }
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
        let thread = post.floor != nil
        HStack(alignment: .top, spacing: 10) {
            if !own && !thread { Avatar(name: post.nickname, size: 36, asset: post.avatarAssetId) }
            VStack(alignment: own && !thread ? .trailing : .leading, spacing: thread ? 10 : 5) {
                HStack(spacing: 5) {
                    if let floor = post.floor {
                        Avatar(name: post.nickname, size: 30, asset: post.avatarAssetId)
                        Glyphs.label(post.nickname).font(.subheadline.weight(.semibold)).foregroundStyle(.primary).lineLimit(1)
                        if post.author == model.timeline?.topic?.author {
                            Text("楼主").foregroundStyle(Color.iris).fontWeight(.semibold)
                        }
                        Spacer(minLength: 4)
                        Text("\(floor) 楼").monospacedDigit().fontWeight(.medium)
                    }
                    if post.pinned && !thread { Image(systemName: "pin.fill").foregroundStyle(Color.iris) }
                    if !own && !thread { Glyphs.label(post.nickname).fontWeight(.medium).lineLimit(1) }
                    if !thread { Text(Date(timeIntervalSince1970: Double(post.createdAt)), style: .time) }
                    if own && model.selected?.direct == true {
                        Text((model.timeline?.peerRead ?? 0) >= post.id ? "已读" : "未读")
                    }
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
                    .padding(.vertical, thread ? 2 : 10).padding(.horizontal, thread ? 0 : 13)
                    .frame(maxWidth: thread ? .infinity : nil, alignment: .leading)
                    .background(thread ? Color.clear : own ? Color.softIris : Color(uiColor: .secondarySystemBackground),
                                in: .rect(cornerRadius: 17))
                    .contextMenu { actions(content, own: own) }
                    .accessibilityActions { actions(content, own: own) }
                    if thread {
                        HStack {
                            Text(Date(timeIntervalSince1970: Double(post.createdAt)), format: .dateTime.month().day().hour().minute())
                            Spacer()
                            if access.send {
                                Button("回复", systemImage: "arrowshape.turn.up.left") {
                                    reply()
                                }.disabled(model.draft.pending != nil)
                            }
                            Menu("更多", systemImage: "ellipsis") { actions(content, own: own) }
                                .labelStyle(.iconOnly).frame(width: 36, height: 36)
                        }.font(.caption).foregroundStyle(.secondary)
                    }
                } else {
                    Text("消息已撤回").font(.footnote).foregroundStyle(.tertiary)
                }
            }
            .frame(maxWidth: .infinity, alignment: own && !thread ? .trailing : .leading)
            .padding(own ? .leading : .trailing, thread ? 0 : 18)
            .padding(thread ? 15 : 0)
            .background(thread ? Color(uiColor: .systemBackground) : .clear, in: .rect(cornerRadius: 15))
        }
        .alert("开启子话题", isPresented: $newThread) {
            TextField("话题标题", text: $threadTitle)
            Button("取消", role: .cancel) {}
            Button("开启") {
                _ = model.messageAction(["kind": "start_topic", "nonce": UUID().uuidString,
                                         "draft": ["source": post.id, "title": threadTitle]])
            }.disabled(threadTitle.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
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

    private func reply() {
        if model.draft.editing != nil { model.draft = Draft() }
        model.draft.replyingTo = post.id
        model.draft.reference = post.summary
        dismiss?()
    }

    @ViewBuilder private func actions(_ content: Post.Content, own: Bool) -> some View {
        if access.send && model.draft.pending == nil {
            Button("引用", systemImage: "arrowshape.turn.up.left") {
                reply()
            }
            if own && content.card == nil {
                Button("编辑", systemImage: "pencil") {
                    model.draft = Draft(text: content.text, editing: post.id, reference: "编辑消息",
                                        attachments: content.attachments ?? [])
                    model.draft.restore(content)
                    dismiss?()
                }
            }
        }
        if model.timeline?.topic == nil && model.selected?.forum == false {
            if let topic = model.timeline?.topics.first(where: { $0.id == post.id }), let place = model.selected {
                Button("查看讨论", systemImage: "text.bubble") { dismiss?(); model.browse(place, topic: topic.id) }
            } else if access.createTopic {
                Button("开启子话题", systemImage: "text.bubble") { newThread = true }
            }
        }
        if access.pin && model.timeline?.topic == nil {
            Button(post.pinned ? "取消置顶" : "频道置顶", systemImage: post.pinned ? "pin.slash" : "pin") {
                _ = model.messageAction(["kind": "pin", "id": post.id, "pinned": !post.pinned])
            }
        }
        if !content.text.isEmpty {
            Button("复制文本", systemImage: "doc.on.doc") {
                UIPasteboard.general.setItems([["public.utf8-plain-text": content.runs.map(\.text).joined()]],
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
    var body: some View {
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
            MessageEditor()
        }
        .padding(.horizontal, 10).padding(.vertical, 6)
        .disabled(model.draft.pending != nil)
    }
}
