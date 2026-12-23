import SwiftUI

struct MessageFindBar: View {
    @Environment(Model.self) private var model
    @FocusState private var focused: Bool

    var body: some View {
        @Bindable var state = model
        HStack(spacing: 0) {
            HStack(spacing: 5) {
                TextField("查找已加载的消息", text: $state.findText)
                    .focused($focused).textInputAutocapitalization(.never)
                    .autocorrectionDisabled().submitLabel(.search)
                    .onSubmit {
                        if model.match == nil { model.findMessages() } else { model.nextMatch(older: true) }
                    }
                    .accessibilityIdentifier("find-message")
                if !model.findText.isEmpty, let match = model.match {
                    Text(match.total == 0 ? "无结果" : match.index == 0 ? "\(match.total) 条" :
                         "\(match.index) / \(match.total)")
                        .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                        .fixedSize()
                }
            }.padding(.horizontal, 12).frame(minHeight: 40).background(Color(uiColor: .tertiarySystemFill), in: .capsule)
            Group {
                Button { model.nextMatch(older: true) } label: { Image(systemName: "chevron.up").frame(width: 44, height: 44) }
                    .accessibilityLabel("上一条匹配消息")
                Button { model.nextMatch(older: false) } label: { Image(systemName: "chevron.down").frame(width: 44, height: 44) }
                    .accessibilityLabel("下一条匹配消息")
            }.disabled((model.match?.total ?? 0) == 0)
            Button { model.closeFind() } label: { Image(systemName: "xmark").frame(width: 44, height: 44) }
                .accessibilityLabel("关闭查找").keyboardShortcut(.escape, modifiers: [])
        }
        .font(.subheadline).padding(.leading, 12).padding(.vertical, 6)
        .onAppear { focused = true }
        .task(id: model.findRequest) {
            try? await Task.sleep(for: .milliseconds(160))
            if !Task.isCancelled && model.match == nil { model.findMessages() }
        }
    }
}

private struct VisiblePost: Equatable {
    let id: Int64
    let offset: Int

    func correction(in row: GeometryProxy) -> CGFloat? {
        guard let viewport = row.bounds(of: .scrollView), viewport.height > 0 else { return nil }
        let local = (row.size.height - viewport.height) * CGFloat(offset) / 1000
        guard abs(viewport.minY - local) > 1 else { return nil }
        return max(0, row.frame(in: .named("message-history")).minY + local)
    }
}

#if DEBUG && targetEnvironment(simulator)
private struct LocationProbe: ViewModifier {
    let id: Int64
    let active: Bool
    @State private var visible = false
    func body(content: Content) -> some View {
        // A recycled lazy row can keep its old geometry on iOS 18. Require
        // visibility for this jump, independent of the previous probe.
        content.onScrollVisibilityChange(threshold: 0.5) { visible = $0 }
        .task(id: visible && active) {
            guard visible, active else { return }
            try? await Task.sleep(for: .milliseconds(250))
            if !Task.isCancelled { DebugChecks.located = id }
        }
    }
}
#endif

struct Conversation: View {
    @Environment(Model.self) private var model
    let page: Timeline
    @State private var following = true
    @State private var navigating = false
    @State private var newCount = 0
    @State private var highlighted: Int64?
    @State private var bottomVisible = false
    @State private var historyEdge = false
    @State private var pendingOlder: Int64?
    @State private var anchor: VisiblePost?
    @State private var aligning: VisiblePost?
    @State private var scroll = ScrollPosition(idType: Int64.self)
    private var topic: Bool { page.topic != nil }

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: topic ? 12 : 2) {
                if let first = page.messages.first, topic && first.floor == 1 {
                    row(first, previous: nil)
                    HStack {
                        Text("全部回复").font(.headline)
                        Text("\(page.topic?.replies ?? 0)").font(.subheadline).foregroundStyle(.secondary)
                        Spacer()
                    }.padding(.top, 8)
                }
                if page.before != nil {
                    Color.clear.frame(height: 5).accessibilityHidden(true)
                        .onScrollVisibilityChange(threshold: 0.1) { historyEdge = $0 }
                }
                if page.messages.isEmpty {
                    ContentUnavailableView("还没有消息", systemImage: "bubble.left.and.bubble.right")
                        .padding(.vertical, 45)
                }
                let rows = page.messages.indices.dropFirst(topic && page.messages.first?.floor == 1 ? 1 : 0)
                    .lazy.map { (index: $0, post: page.messages[$0]) }
                ForEach(rows, id: \.post.id) { index, post in
                    row(post, previous: index > 0 ? page.messages[index - 1] : nil)
                }
            }
            .scrollTargetLayout()
            .padding(.horizontal, topic ? 16 : 10).padding(.top, 10).padding(.bottom, topic ? 10 : 0)
            .coordinateSpace(name: "message-history")
        }
        .scrollPosition($scroll)
        .background(topic ? Color(uiColor: .systemGroupedBackground) : Color(red: 0.916, green: 0.944, blue: 0.971))
        .defaultScrollAnchor(topic || !following || model.restoring != nil ? .top : .bottom, for: .initialOffset)
        .defaultScrollAnchor(!topic && following ? .bottom : nil, for: .sizeChanges)
        .scrollDismissesKeyboard(.interactively)
        // Lazy rows can change their estimated height after a message arrives.
        // Only a scroll gesture should take the reader out of follow mode.
        .onScrollPhaseChange { _, phase, context in
            if phase == .idle && navigating {
                track(context.geometry)
            }
            navigating = phase == .interacting || phase == .decelerating
            if navigating { aligning = nil }
        }
        .onScrollGeometryChange(for: Bool.self) { geo in
            Self.nearEnd(geo)
        } action: { _, atBottom in
            bottomVisible = atBottom
            if navigating { following = atBottom }
            if atBottom && aligning == nil {
                newCount = 0
            }
        }
        .task(id: historyEdge && !navigating && aligning == nil && !model.finding && !model.protected) {
            guard historyEdge, !navigating, aligning == nil, !model.finding, !model.protected else { return }
            try? await Task.sleep(for: .milliseconds(120))
            guard !Task.isCancelled, let cursor = page.before, pendingOlder != cursor, model.restoring == nil,
                  model.path.last?.instance == page.channel.instance, model.path.last?.topic == page.topic?.id,
                  model.messageAction(["kind": "older", "before": cursor]) else { return }
            pendingOlder = cursor
            following = false
        }
        .onChange(of: historyEdge) { _, visible in
            if !visible { pendingOlder = nil }
        }
        .onChange(of: page.before) { previous, _ in
            guard let previous, previous == pendingOlder else { return }
            pendingOlder = nil
            // Preserve the measured reading point on insertion, not the index
            // shifted by the preceding page. Never override a new gesture.
            if !navigating, !following, !model.finding, aligning == nil, let anchor,
               page.messages.contains(where: { $0.id == anchor.id }) {
                seek(anchor.id, offset: anchor.offset)
            }
        }
        .onChange(of: model.restoring, initial: true) { _, position in
            guard let position, model.path.last?.instance == page.channel.instance,
                  model.path.last?.topic == page.topic?.id else { return }
            model.restoring = nil
            following = false
            newCount = page.messages.filter { $0.id > position.latest && $0.content != nil }.count
            seek(position.id, offset: position.offset)
            #if DEBUG && targetEnvironment(simulator)
            DebugChecks.restored = position.id
            #endif
        }
        .task(id: aligning) {
            guard let aligning else { return }
            // Limit corrections to this navigation transition. User gestures,
            // another jump and disappearing views all cancel them immediately.
            try? await Task.sleep(for: .milliseconds(350))
            guard !Task.isCancelled, self.aligning == aligning else { return }
            self.aligning = nil
            if following && !bottomVisible && !navigating { scroll.scrollTo(edge: .bottom) }
        }
        .task(id: navigating || bottomVisible || model.protected || aligning != nil ? nil : anchor) {
            guard !navigating, !bottomVisible, !model.protected, aligning == nil, let anchor else { return }
            try? await Task.sleep(for: .milliseconds(180))
            guard !Task.isCancelled, model.restoring == nil, model.path.last?.instance == page.channel.instance,
                  model.path.last?.topic == page.topic?.id else { return }
            _ = model.messageAction(["kind": "remember", "id": anchor.id, "offset": anchor.offset])
            #if DEBUG && targetEnvironment(simulator)
            DebugChecks.remembered = anchor.id
            DebugChecks.rememberedOffset = anchor.offset
            #endif
        }
        .task(id: bottomVisible && !model.protected && aligning == nil ? page.messages.last?.id : nil) {
            guard bottomVisible, !model.protected, aligning == nil, let id = page.messages.last?.id else { return }
            try? await Task.sleep(for: .milliseconds(350))
            if !Task.isCancelled && model.restoring == nil && model.path.last?.instance == page.channel.instance
                && model.path.last?.topic == page.topic?.id {
                #if DEBUG && targetEnvironment(simulator)
                DebugChecks.latestVisible = id
                #endif
                _ = model.messageAction(["kind": "remember"])
                _ = model.messageAction(["kind": "seen", "id": id])
            }
        }
        .onChange(of: page.messages.last?.id) { previous, latest in
            guard let latest, let previous, latest > previous, model.messagePosition == nil else { return }
            if !model.finding && !navigating && following && (!topic || bottomVisible) {
                seek(latest, offset: 1000)
            } else if !bottomVisible || !following {
                newCount += page.messages.reversed().prefix(while: { $0.id > previous }).count
            }
        }
        .onChange(of: model.messagePosition, initial: true) { _, position in
            guard let position, model.messagePosition == position else { return }
            model.messagePosition = nil
            if let target = position.target {
                locate(target)
            } else {
                jumpToEnd()
            }
        }
        .task(id: highlighted) {
            guard highlighted != nil else { return }
            try? await Task.sleep(for: .milliseconds(1_400))
            if !Task.isCancelled { highlighted = nil }
        }
        .overlay(alignment: .bottomTrailing) {
            VStack(spacing: 10) {
                if !model.quoteTrail.isEmpty {
                    Button {
                        model.returnToQuote()
                    } label: {
                        Image(systemName: "arrow.uturn.forward").frame(width: 44, height: 44)
                    }.accessibilityLabel("返回引用处")
                }
                if !bottomVisible && !page.messages.isEmpty {
                    Button { jumpToEnd() } label: {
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
            .rbleButtonStyle().buttonBorderShape(.circle).tint(Color.iris)
            .padding(.trailing, 14).padding(.bottom, 10)
        }
        if page.access.send && !model.finding { Composer() }
    }

    private static func nearEnd(_ geo: ScrollGeometry) -> Bool {
        // A 1-point sentinel may be rounded out of the viewport by safe-area
        // insets. Compare the actual bounds with a small rounding allowance.
        geo.containerSize.height > 0 && geo.contentSize.height > 0 &&
            geo.visibleRect.maxY >= geo.contentSize.height - 3
    }

    private func track(_ geo: ScrollGeometry) {
        following = Self.nearEnd(geo)
        if following { newCount = 0; model.clearTrail() }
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
                .background(post.content != nil && model.match?.selected == post.id ? Color.yellow.opacity(0.22) :
                             highlighted == post.id ? Color.iris.opacity(0.12) : .clear, in: .rect(cornerRadius: 14))
                #if DEBUG && targetEnvironment(simulator)
                .modifier(LocationProbe(id: post.id, active: highlighted == post.id))
                #endif
        }
        .padding(.top, topic || grouped ? 0 : 5)
        .padding(.bottom, !topic && post.id == page.messages.last?.id ? 10 : 0)
        .id(post.id)
        .background {
            if let target = aligning, target.id == post.id {
                // A lazy stack can revise a tall row's estimated origin when
                // adjacent rows materialise. Only act on a stable measurement.
                GeometryReader { geo in
                    let y = target.correction(in: geo)
                    Color.clear.task(id: y) {
                        guard let y else { return }
                        try? await Task.sleep(for: .milliseconds(40))
                        guard !Task.isCancelled, aligning == target else { return }
                        scroll.scrollTo(y: y)
                    }
                }
            }
        }
        .onGeometryChange(for: Int?.self) { geo in
            guard let viewport = geo.bounds(of: .scrollView), viewport.height > 0,
                  viewport.midY >= -3, viewport.midY <= geo.size.height + 3 else { return nil }
            // Match the relative point within the message to the same point
            // in the viewport. This also works for a post taller than a screen.
            let delta = geo.size.height - viewport.height
            let y = abs(delta) < 1 ? 0.5 : min(1, max(0, viewport.minY / delta))
            return Int((y * 1000).rounded())
        } action: { offset in
            if let offset { anchor = VisiblePost(id: post.id, offset: offset) }
        }
    }

    private func seek(_ id: Int64, offset: Int) {
        let fraction = min(1000, max(0, offset))
        aligning = VisiblePost(id: id, offset: fraction)
        scroll.scrollTo(id: id, anchor: UnitPoint(x: 0.5, y: CGFloat(fraction) / 1000))
    }

    private func locate(_ id: Int64) {
        guard page.messages.contains(where: { $0.id == id }) else { return }
        following = id == page.messages.last?.id
        #if DEBUG && targetEnvironment(simulator)
        DebugChecks.located = nil
        #endif
        highlighted = id
        seek(id, offset: following ? 1000 : 500)
    }

    private func jumpToEnd() {
        aligning = nil
        following = true
        newCount = 0
        model.closeFind()
        model.clearTrail()
        highlighted = nil
        if let last = page.messages.last { seek(last.id, offset: 1000) }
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

// The same two lines are used for received and sent posts. Constrain
// ornaments before compressing the member's name or wrapping the row.
private struct AuthorLine: View {
    @Environment(Model.self) private var model
    @State private var hovering = false
    let post: Post
    let trailing: Bool
    @State private var badge: Equipment.Item?
    @State private var expanded = false

    var body: some View {
        let titles = post.equipment?.titles ?? []
        let badges = post.equipment?.badges ?? []
        VStack(alignment: trailing ? .trailing : .leading, spacing: 2) {
            HStack(spacing: 4) {
                if !titles.isEmpty {
                    Button { expanded = true } label: {
                        HStack(spacing: 2) {
                            ForEach(titles.prefix(2)) { item in
                                TitlePlate(item: item, limit: 88)
                            }
                            if titles.count > 2 { Text("+\(titles.count - 2)").fixedSize() }
                        }
                    }.buttonStyle(.plain).font(.caption2)
                }
                if model.canMention(post.author) {
                    Button { model.quickMention(post.author, name: post.nickname) } label: {
                        HStack(spacing: 2) {
                            if hovering { Image(systemName: "at") }
                            Glyphs.label(post.nickname)
                        }.font(.footnote.weight(.semibold)).foregroundStyle(hovering ? Color.iris : .secondary)
                            .contentShape(.rect)
                    }.buttonStyle(.plain).layoutPriority(1).hoverEffect(.highlight)
                        .onHover { hovering = $0 }.accessibilityLabel("提及\(post.nickname)")
                } else {
                    Glyphs.label(post.nickname).font(.footnote.weight(.semibold))
                        .foregroundStyle(.secondary).layoutPriority(1)
                }
                DeviceMark(post.platform)
                if post.pinned { Image(systemName: "pin.fill").font(.caption2).foregroundStyle(.secondary) }
            }.lineLimit(1)
            if !badges.isEmpty {
                HStack(spacing: 5) {
                    ForEach(badges.prefix(6)) { item in
                        Button { badge = item } label: {
                            Emblem(key: item.art, size: 17, maxWidth: min(78, 214 / CGFloat(min(6, badges.count))))
                                .frame(minWidth: 20, minHeight: 20).contentShape(.rect)
                        }.accessibilityLabel(item.text ?? "徽章")
                    }
                    if badges.count > 6 {
                        Button("+\(badges.count - 6)") { expanded = true }.font(.caption2)
                    }
                }.buttonStyle(.plain)
            }
        }
        .popover(item: $badge) { item in
            VStack(spacing: 10) {
                Emblem(key: item.art, size: 78, maxWidth: 232)
                Glyphs.label(item.text ?? "").font(.callout.weight(.medium))
            }.padding().presentationCompactAdaptation(.popover)
        }
        .sheet(isPresented: $expanded) {
            List {
                if !titles.isEmpty { Section("头衔") { ForEach(titles) { TitlePlate(item: $0) } } }
                if !badges.isEmpty {
                    Section("徽章") {
                        ForEach(badges) { item in
                            HStack { Emblem(key: item.art, size: 29, maxWidth: 118); Glyphs.label(item.text ?? "") }
                        }
                    }
                }
            }.presentationDetents([.medium, .large])
        }
    }
}

struct MessageRow: View {
    @Environment(Model.self) private var model
    @Environment(\.openURL) private var openURL
    let post: Post
    let access: Timeline.Access
    var grouped = false
    var fromPins = false
    var dismiss: (() -> Void)?
    @State private var withdrawing = false
    @State private var newThread = false
    @State private var threadTitle = ""
    private func launch(_ url: URL) {
        openURL(url) { accepted in
            if !accepted { model.error("无法打开链接，请检查是否已安装对应的应用。") }
        }
    }

    private var status: Text {
        let receipt = post.author == model.account?.id && model.selected?.direct == true
            ? ((model.timeline?.peerRead ?? 0) >= post.id ? " 已读" : " 未读") : ""
        return Text(verbatim: (post.editedAt != nil ? "已编辑 " : "") + receipt)
            .font(.caption2).foregroundStyle(.secondary)
    }

    private func rich(_ runs: [Post.Run]) -> Text {
        var result = Text("")
        for run in runs {
            var text = Glyphs.label(run.text)
            // The shared core supplies checked destinations for visible
            // scheme:// text. Cards and media still use webLink exclusively.
            if let raw = run.url, let link = URL(string: raw, encodingInvalidCharacters: false) {
                var label = AttributedString(run.player?.label ?? run.text)
                label.link = link
                label.underlineStyle = .single
                text = Text(label).fontWeight(.semibold).underline()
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

    @ViewBuilder private var portrait: some View {
        if grouped || post.content == nil { Color.clear.frame(width: 32, height: 1) }
        else { Avatar(name: post.nickname, size: 32, asset: post.avatarAssetId, equipment: post.equipment, recipient: post.author, onOpen: dismiss) }
    }

    var body: some View {
        let own = post.author == model.account?.id
        let thread = post.floor != nil
        HStack(alignment: .top, spacing: 10) {
            if !thread && !own { portrait }
            VStack(alignment: own && !thread ? .trailing : .leading, spacing: thread ? 10 : 3) {
                if let floor = post.floor {
                    HStack(spacing: 5) {
                        Avatar(name: post.nickname, size: 30, asset: post.avatarAssetId, equipment: post.equipment, recipient: post.author, onOpen: dismiss)
                        AuthorLine(post: post, trailing: false)
                        if post.author == model.timeline?.topic?.author {
                            Text("楼主").foregroundStyle(Color.iris).fontWeight(.semibold)
                        }
                        Spacer(minLength: 4)
                        Text("\(floor) 楼").monospacedDigit().fontWeight(.medium)
                        if post.editedAt != nil { Text("已编辑") }
                    }.font(.caption).foregroundStyle(.secondary)
                }
                if let content = post.content {
                    let files = content.attachments ?? []
                    let photos = files.filter { $0.target?.kind == "image" }
                    let photo = !thread && !files.isEmpty && photos.count == files.count &&
                        content.runs.isEmpty && post.quote == nil && content.card == nil
                    if !thread && !grouped {
                        AuthorLine(post: post, trailing: own)
                    }
                    VStack(alignment: .leading, spacing: thread ? 9 : 4) {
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
                        if let assist = content.runs.first?.assist {
                            RemoteAssistCard(invite: assist, open: launch, copy: copyLink)
                        } else if !content.runs.isEmpty && !content.tableOnly {
                            rich(content.runs)
                                .fixedSize(horizontal: false, vertical: true)
                                .environment(\.openURL, OpenURLAction { url in
                                    guard content.runs.contains(where: { $0.url == url.absoluteString }) else {
                                        return .discarded
                                    }
                                    launch(url)
                                    return .handled
                                })
                        }
                        if let code = content.tableCode {
                            TableCard(code: code, open: launch, copy: copyLink).id(code)
                        }
                        ForEach(content.runs.compactMap(\.player), id: \.src) { video in
                            InlinePlayer(video: video, message: post.id)
                        }
                        ForEach(files, id: \.self) { file in
                            if (photos.count >= 3 || photos.count == 2 && files.count == 2),
                               file.target?.kind == "image" {
                                if file == photos.first {
                                    PhotoAlbum(post: post.id, photos: photos, fromPins: fromPins).id(photos)
                                }
                            } else {
                                MessageAttachment(post: post.id, file: file, fromPins: fromPins, thumbnailOnly: photo,
                                    size: content.imageSizes?.first { $0.uploadId == file.uploadId }) { launch($0) }
                            }
                        }
                        if let card = content.card {
                            CardView(card: card) { raw in if let url = webLink(raw) { launch(url) } }
                        }
                    }
                    .modifier(ChatSkin(key: post.equipment?.chatBubble?.first?.art, forum: thread, mine: own, bare: photo || content.tableOnly || content.runs.first?.assist != nil))
                    .contextMenu { actions(content, own: own) }
                    .accessibilityActions { actions(content, own: own) }
                    if !thread && (post.editedAt != nil || (own && model.selected?.direct == true)) {
                        status
                    }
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
            if !thread && own { portrait }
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
    }

    private func copyLink(_ url: String) {
        UIPasteboard.general.setItems([["public.utf8-plain-text": url]],
                                     options: [.localOnly: true, .expirationDate: Date.now.addingTimeInterval(300)])
    }

    private func reply() {
        model.closeFind()
        if model.draft.editing != nil { model.draft = Draft() }
        let mention = model.canMention(post.author)
        model.draft.quote(post, mention: mention)
        model.composerRequest = Model.ComposerRequest(draft: model.draft.id, member: nil, name: "")
        dismiss?()
    }

    @ViewBuilder private func actions(_ content: Post.Content, own: Bool) -> some View {
        Text(Date(timeIntervalSince1970: Double(post.createdAt)), format: .dateTime.month().day().hour().minute())
        if access.send && model.draft.pending == nil {
            Button("引用", systemImage: "arrowshape.turn.up.left") {
                reply()
            }
            if own && content.card == nil {
                Button("编辑", systemImage: "pencil") {
                    model.closeFind()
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
        let links = (content.runs.compactMap(\.url) + [content.card?.url].compactMap { $0 })
            .reduce(into: [String]()) { if !$0.contains($1) { $0.append($1) } }
        if links.count > 1 {
            Menu("复制链接", systemImage: "link") {
                ForEach(links, id: \.self) { url in
                    Button { copyLink(url) } label: { Text(verbatim: url).lineLimit(2) }
                }
            }
        } else if let url = links.first {
            Button("复制链接", systemImage: "link") { copyLink(url) }
        }
        if !content.text.isEmpty {
            Button("复制文本", systemImage: "doc.on.doc") {
                UIPasteboard.general.setItems([["public.utf8-plain-text": content.runs.first?.assist == nil ? content.runs.map(\.text).joined() : content.text]],
                                              options: [.localOnly: true, .expirationDate: Date.now.addingTimeInterval(300)])
            }
        }
        if own || access.moderate {
            Button("撤回", systemImage: "trash", role: .destructive) { withdrawing = true }
        }
    }
}

private struct RemoteAssistCard: View {
    let invite: Post.Assist
    let open: (URL) -> Void
    let copy: (String) -> Void
    @State private var copied: String?
    private let green = Color(red: 0.03, green: 0.45, blue: 0.40)

    private func field(_ title: String, value: String, mask: Bool = false) -> some View {
        Button {
            copy(value)
            copied = title
        } label: {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 3) {
                    Text(copied == title ? "已复制" : title).lineLimit(1).minimumScaleFactor(0.7)
                    Spacer(minLength: 0)
                    Image(systemName: copied == title ? "checkmark" : "doc.on.doc")
                }.font(.caption2.weight(.medium)).foregroundStyle(green)
                Text(verbatim: mask ? "••••••••" : value).monospacedDigit()
                    .font(.subheadline.bold()).lineLimit(1).minimumScaleFactor(0.55)
            }.padding(10).frame(maxWidth: .infinity, alignment: .leading)
                .background(.white, in: .rect(cornerRadius: 11))
        }.buttonStyle(.plain).accessibilityLabel(copied == title ? "已复制" : title)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 11) {
            HStack(spacing: 10) {
                Image(systemName: "desktopcomputer").font(.body.weight(.medium)).foregroundStyle(.white)
                    .frame(width: 34, height: 34).background(green, in: .rect(cornerRadius: 10))
                Text("网易 UU 远程").font(.headline)
            }
            HStack(spacing: 7) {
                field("复制 ID", value: invite.device)
                field("复制验证码", value: invite.code, mask: true)
            }
            Button {
                if let url = webLink(invite.url) { open(url) }
            } label: {
                HStack { Text("发起远程协助"); Image(systemName: "arrow.up.right") }
                    .font(.subheadline.weight(.semibold)).frame(maxWidth: .infinity, minHeight: 42)
                    .foregroundStyle(.white).background(green, in: .rect(cornerRadius: 11))
            }.buttonStyle(.plain)
        }.padding(13).frame(maxWidth: 322)
            .background(LinearGradient(colors: [Color(red: 0.86, green: 0.97, blue: 0.93),
                                                 Color(red: 0.93, green: 0.95, blue: 1)],
                                       startPoint: .topLeading, endPoint: .bottomTrailing), in: .rect(cornerRadius: 16))
            .privacySensitive()
            .task(id: copied) {
                guard copied != nil else { return }
                try? await Task.sleep(for: .seconds(1.5))
                if !Task.isCancelled { copied = nil }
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
                        model.draft.cancelQuote()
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
