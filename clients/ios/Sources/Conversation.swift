import SwiftUI

struct Conversation: View {
    @Environment(Model.self) private var model
    let page: Timeline
    @State private var following = true
    @State private var navigating = false
    @State private var newCount = 0
    @State private var returnTo: Int64?
    @State private var highlighted: Int64?
    @State private var bottomVisible = false
    private var topic: Bool { page.topic != nil }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: topic ? 12 : 6) {
                    if let first = page.messages.first, topic && first.floor == 1 {
                        row(first, previous: nil)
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
                    ForEach(page.messages.enumerated().dropFirst(topic && page.messages.first?.floor == 1 ? 1 : 0),
                            id: \.element.id) { index, post in
                        row(post, previous: index > 0 ? page.messages[index - 1] : nil)
                    }
                    Color.clear.frame(height: 1).id("end")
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
                bottomVisible = atBottom
                if navigating || atBottom { following = atBottom }
                if atBottom {
                    newCount = 0
                }
            }
            .task(id: bottomVisible && !model.protected ? page.messages.last?.id : nil) {
                guard bottomVisible, !model.protected, let id = page.messages.last?.id else { return }
                try? await Task.sleep(for: .milliseconds(350))
                if !Task.isCancelled {
                    #if DEBUG && targetEnvironment(simulator)
                    DebugChecks.latestVisible = id
                    #endif
                    _ = model.messageAction(["kind": "seen", "id": id])
                }
            }
            .onChange(of: page.messages.last?.id) { previous, latest in
                guard let latest, let previous, latest > previous else { return }
                if following && (!topic || bottomVisible) {
                    jumpToEnd(proxy)
                } else if !bottomVisible || !following {
                    newCount += page.messages.reversed().prefix(while: { $0.id > previous }).count
                }
            }
            .onChange(of: model.messagePosition, initial: true) { _, position in
                guard let position else { return }
                model.messagePosition = nil
                if let target = position.target {
                    returnTo = position.origin
                    locate(target, proxy)
                } else {
                    jumpToEnd(proxy)
                }
            }
            .task(id: highlighted) {
                guard highlighted != nil else { return }
                try? await Task.sleep(for: .milliseconds(1_400))
                if !Task.isCancelled { highlighted = nil }
            }
            .overlay(alignment: .bottomTrailing) {
                VStack(spacing: 10) {
                    if let origin = returnTo, page.messages.contains(where: { $0.id == origin }) {
                        Button {
                            returnTo = nil
                            locate(origin, proxy)
                        } label: {
                            Image(systemName: "arrow.uturn.forward").frame(width: 44, height: 44)
                        }.accessibilityLabel("返回引用处")
                    }
                    if !bottomVisible && !page.messages.isEmpty {
                        Button { jumpToEnd(proxy) } label: {
                            Image(systemName: "chevron.down").fontWeight(.semibold).frame(width: 44, height: 44)
                        }
                        .accessibilityLabel(topic ? "跳到最新回复" : "跳到最新消息")
                        .accessibilityValue(newCount > 0 ? "\(newCount) 条新消息" : "")
                        .accessibilityIdentifier("latest-message")
                        .overlay(alignment: .top) {
                            if newCount > 0 {
                                Text(newCount > 99 ? "99+" : "\(newCount)").font(.caption.bold()).monospacedDigit()
                                    .foregroundStyle(.white).padding(.horizontal, 6).frame(minWidth: 20, minHeight: 20)
                                    .background(Color.iris, in: .capsule).offset(y: -9).allowsHitTesting(false)
                            }
                        }
                    }
                }
                .buttonStyle(.glass).buttonBorderShape(.circle).tint(Color.iris)
                .padding(.trailing, 14).padding(.bottom, 10)
            }
        }
        if page.access.send { Composer() }
    }

    private static func nearEnd(_ geo: ScrollGeometry) -> Bool {
        // A 1-point sentinel may be rounded out of the viewport by safe-area
        // insets. Compare the actual bounds with a small rounding allowance.
        geo.containerSize.height > 0 && geo.contentSize.height > 0 &&
            geo.visibleRect.maxY >= geo.contentSize.height - 3
    }

    private func track(_ geo: ScrollGeometry) {
        following = Self.nearEnd(geo)
        if following { newCount = 0; returnTo = nil }
    }

    private func row(_ post: Post, previous: Post?) -> some View {
        let date = Date(timeIntervalSince1970: Double(post.createdAt))
        let calendar = Calendar.current
        let sameDay = previous.map {
            calendar.isDate(Date(timeIntervalSince1970: Double($0.createdAt)), inSameDayAs: date)
        } ?? false
        let grouped = !topic && sameDay && previous.map { post.groups(after: $0) } == true
        return VStack(spacing: 12) {
            if !topic && !sameDay {
                Text(calendar.isDateInToday(date) ? "今天" : calendar.isDateInYesterday(date) ? "昨天" :
                     date.formatted(.dateTime.year().month().day()))
                    .font(.caption.weight(.medium)).foregroundStyle(.secondary)
                    .padding(.horizontal, 10).padding(.vertical, 4).background(.thinMaterial, in: .capsule)
            }
            MessageRow(post: post, access: page.access, grouped: grouped)
                .background(highlighted == post.id ? Color.iris.opacity(0.12) : .clear, in: .rect(cornerRadius: 14))
                #if DEBUG && targetEnvironment(simulator)
                .onScrollVisibilityChange(threshold: 0.2) { visible in
                    if visible && highlighted == post.id { DebugChecks.located = post.id }
                }
                #endif
        }
        .padding(.top, topic || grouped ? 0 : 9)
        .id(post.id)
    }

    private func locate(_ id: Int64, _ proxy: ScrollViewProxy) {
        guard page.messages.contains(where: { $0.id == id }) else { return }
        following = id == page.messages.last?.id
        highlighted = id
        proxy.scrollTo(id, anchor: .center)
    }

    private func jumpToEnd(_ proxy: ScrollViewProxy) {
        following = true
        newCount = 0
        returnTo = nil
        highlighted = nil
        proxy.scrollTo("end", anchor: .bottom)
    }
}

private struct SwipeReply: ViewModifier {
    let enabled: Bool
    let reply: () -> Void
    @GestureState private var amount: CGFloat = 0
    private let threshold: CGFloat = 56

    private func distance(_ translation: CGSize) -> CGFloat {
        guard -translation.width > abs(translation.height) * 1.5 else { return 0 }
        return min(threshold * 1.3, -translation.width)
    }

    func body(content: Content) -> some View {
        content
            .offset(x: -amount)
            .background(alignment: .trailing) {
                Image(systemName: "arrowshape.turn.up.left.fill").foregroundStyle(Color.iris)
                    .frame(width: 44, height: 44).background(Color.softIris, in: .circle)
                    .opacity(min(1, amount / threshold)).accessibilityHidden(true).allowsHitTesting(false)
            }
            .sensoryFeedback(.impact(weight: .medium), trigger: amount >= threshold) { _, ready in ready }
            .simultaneousGesture(
                DragGesture(minimumDistance: 16, coordinateSpace: .global)
                    .updating($amount) { value, amount, _ in amount = distance(value.translation) }
                    .onEnded { value in
                        if distance(value.translation) >= threshold { reply() }
                    }, isEnabled: enabled
            )
    }
}

struct MessageRow: View {
    @Environment(Model.self) private var model
    @Environment(\.openURL) private var openURL
    let post: Post
    let access: Timeline.Access
    var grouped = false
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
            if !own && !thread {
                if grouped { Color.clear.frame(width: 36, height: 1) }
                else { Avatar(name: post.nickname, size: 36, asset: post.avatarAssetId, equipment: post.equipment) }
            }
            VStack(alignment: own && !thread ? .trailing : .leading, spacing: thread ? 10 : 5) {
                HStack(spacing: 5) {
                    if let floor = post.floor {
                        Avatar(name: post.nickname, size: 30, asset: post.avatarAssetId, equipment: post.equipment)
                        Glyphs.label(post.nickname).font(.subheadline.weight(.semibold)).foregroundStyle(.primary).lineLimit(1)
                        if post.author == model.timeline?.topic?.author {
                            Text("楼主").foregroundStyle(Color.iris).fontWeight(.semibold)
                        }
                        Spacer(minLength: 4)
                        Text("\(floor) 楼").monospacedDigit().fontWeight(.medium)
                    }
                    if post.pinned && !thread { Image(systemName: "pin.fill").foregroundStyle(Color.iris) }
                    if !own && !thread && !grouped { Glyphs.label(post.nickname).fontWeight(.medium).lineLimit(1) }
                    if !thread { Text(Date(timeIntervalSince1970: Double(post.createdAt)), style: .time) }
                    if own && model.selected?.direct == true {
                        Text((model.timeline?.peerRead ?? 0) >= post.id ? "已读" : "未读")
                    }
                    if post.editedAt != nil { Text("已编辑") }
                }.font(.caption).foregroundStyle(.secondary)
                if !grouped { Nameplate(equipment: post.equipment) }
                if let content = post.content {
                    VStack(alignment: .leading, spacing: 9) {
                        if let quote = post.quote {
                            Button {
                                if model.messageAction(["kind": "locate", "id": quote.id, "origin": post.id]) { dismiss?() }
                            } label: {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(quote.nickname).fontWeight(.semibold).foregroundStyle(Color.iris).lineLimit(1)
                                    Text(quote.summary ?? "消息已撤回").foregroundStyle(.secondary).lineLimit(2)
                                }
                                .font(.footnote).padding(.horizontal, 9).padding(.vertical, 6)
                                .background(Color.iris.opacity(0.08), in: .rect(cornerRadius: 7))
                                .overlay(alignment: .leading) { Capsule().fill(Color.iris).frame(width: 3) }
                            }.buttonStyle(.plain).accessibilityHint("跳转到原消息")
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
                    .modifier(ChatSkin(key: post.equipment?.chatBubble?.first?.art, forum: thread, mine: own))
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
        .modifier(SwipeReply(enabled: access.send && post.content != nil && model.draft.pending == nil &&
                             model.draft.editing == nil && dismiss == nil, reply: reply))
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
