import SwiftUI

extension Color {
    static let iris = Color(red: 0.14, green: 0.43, blue: 0.68)
    static let leaf = Color(red: 0.03, green: 0.44, blue: 0.33)
    static let softIris = Color.iris.opacity(0.10)
}

struct Bird: View {
    let size: CGFloat
    var body: some View {
        Image("Bird").resizable().scaledToFit().frame(width: size, height: size)
            .accessibilityHidden(true)
    }
}

struct NoticeLayer: View {
    @Environment(Model.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduce
    var body: some View {
        Group {
            if !model.message.isEmpty && !model.protected {
                Notice(text: model.message, failed: model.failed) { model.clearMessage() }
                    .id(model.message)
                    .transition(reduce ? .opacity : .move(edge: .top).combined(with: .opacity))
                    .task(id: model.message) {
                        let text = model.message
                        UIAccessibility.post(notification: .announcement, argument: text)
                        try? await Task.sleep(for: .seconds(model.failed ? 5 : 3))
                        if !Task.isCancelled && model.message == text { model.clearMessage() }
                    }
                    .gesture(DragGesture(minimumDistance: 14).onEnded { gesture in
                        if gesture.translation.height < -18 { model.clearMessage() }
                    })
            }
        }
        .animation(reduce ? nil : .snappy(duration: 0.24), value: model.message)
    }
}

struct Notice: View {
    let text: String
    let failed: Bool
    let close: () -> Void
    var body: some View {
        HStack {
            Image(systemName: failed ? "exclamationmark.circle.fill" : "checkmark.circle.fill")
            Text(text).font(.subheadline).frame(maxWidth: .infinity, alignment: .leading)
            Button("关闭", systemImage: "xmark", action: close)
                .labelStyle(.iconOnly).frame(width: 44, height: 44)
        }
        .padding(.leading, 14)
        .foregroundStyle(failed ? Color.red : .leaf)
        .padding(.vertical, 4)
        .background(.regularMaterial, in: .rect(cornerRadius: 19))
        .shadow(color: .black.opacity(0.14), radius: 12, y: 5)
        .padding(.horizontal).padding(.top, 8)
    }
}

struct Nameplate: View {
    let equipment: Equipment?
    var body: some View {
        if let equipment {
            let badges = equipment.badges
            if equipment.nameplate != nil || !badges.isEmpty {
                HStack(alignment: .center, spacing: 2) {
                    ForEach(equipment.titles.prefix(2)) { title in
                        TitlePlate(item: title, limit: 88)
                    }
                    if equipment.titles.count > 2 { Text("+\(equipment.titles.count - 2)").fixedSize() }
                    if let first = badges.first?.text {
                        HStack(spacing: 3) {
                            Emblem(key: badges.first?.art)
                            Glyphs.label(first)
                            if badges.count > 1 { Text("+\(badges.count - 1)").fixedSize() }
                        }
                        .foregroundStyle(Color.leaf)
                        .accessibilityElement(children: .ignore)
                        .accessibilityLabel("徽章 " + badges.compactMap(\.text).joined(separator: "、"))
                    }
                }
                .lineLimit(1).font(.caption)
            }
        }
    }
}

struct Avatar: View {
    let name: String
    var talking = false
    var size: CGFloat = 42
    var asset: Int64?
    var equipment: Equipment?
    var recipient: Int64?
    var onOpen: (() -> Void)?
    var away = false
    var compact = false

    var body: some View {
        if let recipient, recipient > 0 {
            MemberCardButton(id: recipient, onOpen: onOpen) { image.contentShape(Circle()) }
                .accessibilityLabel("查看\(name)的资料")
        } else { image }
    }

    private var image: some View {
        Glyphs.label(String(name.prefix(1)))
            .font(.system(size: size * 0.43, weight: .semibold))
            .foregroundStyle(talking ? Color.leaf : .iris)
            .frame(width: size, height: size)
            .background((talking ? Color.leaf : .iris).opacity(0.12), in: .circle)
            .overlay {
                if let key = equipment?.avatar?.first?.art ?? asset.map({ DecorationKey(assetId: $0, revision: 0) }) {
                    DecorationReader(key: key) { skin in
                        if let skin {
                            ArtworkView(art: skin.base, cover: true).frame(width: size, height: size).clipShape(.circle)
                        }
                    }
                }
            }
            .overlay {
                if !compact, let key = equipment?.avatarFrame?.first?.art {
                    DecorationReader(key: key) { skin in
                        if let skin {
                            ZStack {
                                ArtworkView(art: skin.base, allowOverflow: true).aspectRatio(skin.base.ratio, contentMode: .fit)
                                ForEach(Array(skin.layers.enumerated()), id: \.offset) { _, image in
                                    ArtworkView(art: image, allowOverflow: true).aspectRatio(image.ratio, contentMode: .fit)
                                }
                            }.frame(width: size * 1.38, height: size * 1.38)
                        }
                    }
                }
            }
            .overlay(Circle().strokeBorder(talking ? Color.leaf : .clear, lineWidth: 2))
            .overlay(alignment: .bottomTrailing) {
                if away {
                    let diameter = min(25, max(15, size * 0.42))
                    Image(systemName: "moon.fill").font(.system(size: diameter * 0.52, weight: .bold))
                        .foregroundStyle(Color.brown).frame(width: diameter, height: diameter)
                        .background(Color.yellow, in: .circle)
                        .overlay(Circle().stroke(.white, lineWidth: 2))
                        .offset(x: diameter * 0.13, y: diameter * 0.13)
                }
            }
            .accessibilityHidden(true)
    }
}

struct About: View {
    @Environment(\.dismiss) private var dismiss
    var body: some View {
        NavigationStack {
            List {
                Section {
                    VStack(spacing: 6) {
                        Bird(size: 115)
                        Text("Rble").font(.largeTitle.bold())
                        Text(Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "")
                            .font(.footnote).foregroundStyle(.secondary)
                    }.frame(maxWidth: .infinity).listRowBackground(Color.clear)
                }
                Section {
                    if let url = URL(string: "https://istrih.github.io/rble-docs/documentation/using/privacy/") {
                        Link("隐私与数据使用", destination: url)
                    }
                    if let url = URL(string: "https://github.com/isTrih") {
                        Link("三氢 @istrih", destination: url)
                    }
                    if let url = URL(string: "https://github.com/isTrih/rble") {
                        Link("github.com/isTrih/rble", destination: url)
                    }
                }
                Section("致谢") {
                    if let url = URL(string: "https://toss.im/tossface/copyright") {
                        Link("Toss Face · Toss Team", destination: url)
                    }
                    Text("IP 地址位置数据由纯真 CZ88 提供支持").font(.footnote)
                    NavigationLink("开源许可") { Licenses() }
                }
            }
            .navigationTitle("关于").navigationBarTitleDisplayMode(.inline)
            .toolbar { Button("完成") { dismiss() } }
        }
    }
}

private struct Licenses: View {
    @State private var text = ""
    var body: some View {
        ScrollView {
            Text(verbatim: text).font(.caption).textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading).padding()
        }
        .navigationTitle("开源许可")
        .task {
            text = [("LICENSE", nil), ("LICENSE", "txt"), ("Third-Party", "txt")].compactMap { name, ext in
                guard let url = Bundle.main.url(forResource: name, withExtension: ext) else { return nil }
                return try? String(contentsOf: url, encoding: .utf8)
            }.joined(separator: "\n\n")
        }
    }
}

struct AwayTag: View {
    var body: some View {
        Text("暂离").font(.caption2.bold()).fixedSize()
            .foregroundStyle(Color(red: 0.51, green: 0.26, blue: 0))
            .padding(.vertical, 3).padding(.horizontal, 6)
            .background(Color(red: 1, green: 0.93, blue: 0.74), in: .capsule)
    }
}

struct AwayButton: View {
    @Environment(Model.self) private var model

    var body: some View {
        let away = model.account?.away == true
        Button { model.toggleAway() } label: {
            HStack(spacing: 4) {
                Image(systemName: away ? "checkmark.circle.fill" : "moon.fill")
                Text(away ? "我回来了" : "暂离").fixedSize()
            }
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(away ? Color.white : Color(red: 0.51, green: 0.26, blue: 0))
            .padding(.horizontal, 11).frame(minHeight: 31)
            .background(away ? Color.leaf : Color(red: 1, green: 0.93, blue: 0.74), in: .capsule)
        }
        .buttonStyle(.plain).disabled(model.changingStatus)
    }
}

struct ProfileBanner: View {
    let id: Int64?
    var body: some View {
        Color.clear.aspectRatio(2.5, contentMode: .fit)
            .overlay {
                Image("ProfileHills").resizable().scaledToFill()
                if let id, id > 0 {
                    DecorationReader(key: DecorationKey(assetId: id, revision: 0)) { skin in
                        if let art = skin?.base { ArtworkView(art: art, cover: true) }
                    }
                }
            }.clipped().accessibilityHidden(true)
    }
}

struct BadgeStrip: View {
    let badges: [Equipment.Item]
    @State private var selected: Equipment.Item?
    var body: some View {
        HStack(spacing: 5) {
            ForEach(badges.prefix(3)) { badge in
                Button { selected = badge } label: {
                    Emblem(key: badge.art, size: 22, maxWidth: badges.count > 3 ? 40 : 56)
                        .frame(minHeight: 34).contentShape(.rect)
                }.accessibilityLabel(badge.text ?? "徽章")
            }
            if badges.count > 3 {
                NavigationLink {
                    ScrollView {
                        LazyVGrid(columns: [GridItem(.adaptive(minimum: 130), spacing: 12)], spacing: 12) {
                            ForEach(badges) { item in
                                VStack(spacing: 12) {
                                    Emblem(key: item.art, size: 62, maxWidth: 120)
                                    Glyphs.label(item.text ?? "").font(.subheadline.weight(.medium))
                                        .multilineTextAlignment(.center)
                                }.frame(maxWidth: .infinity, minHeight: 136)
                                    .background(Color(uiColor: .secondarySystemBackground), in: .rect(cornerRadius: 17))
                            }
                        }.padding()
                    }.navigationTitle("全部徽章 · \(badges.count)").navigationBarTitleDisplayMode(.inline)
                } label: {
                    HStack(spacing: 3) {
                        Text("+\(badges.count - 3)").monospacedDigit()
                        Image(systemName: "chevron.right").font(.caption2)
                    }.font(.caption.bold()).foregroundStyle(.secondary).padding(.horizontal, 8).frame(height: 26)
                        .background(Color(uiColor: .secondarySystemBackground), in: .capsule)
                }.accessibilityLabel("查看全部 \(badges.count) 枚徽章")
            }
        }.buttonStyle(.plain)
            .popover(item: $selected) { badge in
                VStack(spacing: 12) {
                    Emblem(key: badge.art, size: 76, maxWidth: 220)
                    Glyphs.label(badge.text ?? "").font(.subheadline.weight(.medium))
                }.padding().presentationCompactAdaptation(.popover)
            }
    }
}

struct MemberCardButton<Label: View>: View {
    let id: Int64
    var onOpen: (() -> Void)?
    @ViewBuilder let label: () -> Label
    @State private var presented = false

    var body: some View {
        Button { presented = true } label: { label() }
            .buttonStyle(.plain)
            .popover(isPresented: $presented, attachmentAnchor: .rect(.bounds)) {
                MemberCard(id: id, onOpen: onOpen)
                    .frame(idealWidth: 348, maxWidth: 370, idealHeight: 478, maxHeight: 500)
                    .presentationCompactAdaptation(.popover)
            }
    }
}

private struct MemberCard: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    let id: Int64
    var onOpen: (() -> Void)?

    var body: some View {
        NavigationStack {
            Group {
                if let card = model.memberCard, card.id == id {
                    ScrollView {
                        DecorationReader(key: card.equipment?.profileBackground?.first?.art) { skin in
                            let outsets = FrameOutsets(skin?.frameOutsets, legacy: skin == nil ? 0 : skin?.frameOutset)
                            profile(card)
                                .background(.white)
                                .clipShape(.rect(cornerRadius: 21))
                                .shadow(color: .black.opacity(0.07), radius: 11, y: 4)
                                .overlay {
                                    if let skin {
                                        ArtworkView(art: skin.base, allowOverflow: true, insets: skin.insets,
                                                    bubbleScale: 0, regions: skin.fixedRegions ?? FixedRegions())
                                            .padding(outsets.overlay).allowsHitTesting(false)
                                    }
                                }
                                .frame(maxWidth: 332)
                                .padding(outsets.clearance)
                        }
                    }.scrollBounceBehavior(.basedOnSize).background(Color(uiColor: .systemGroupedBackground))
                } else if model.loadingCard {
                    ProgressView("正在获取资料")
                } else {
                    ContentUnavailableView {
                        Label("暂时无法查看该成员", systemImage: "person.crop.circle.badge.questionmark")
                    } actions: {
                        Button("重试") { model.fetchCard(id) }
                    }
                }
            }
            .navigationTitle("成员资料").navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("完成") { dismiss() } } }
        }
        .onAppear { model.fetchCard(id) }
        .emojiText()
    }

    private func action(_ title: String, _ icon: String, primary: Bool, perform: @escaping () -> Void) -> some View {
        Button(action: perform) {
            Label(title, systemImage: icon).font(.subheadline.weight(.semibold))
                .frame(maxWidth: .infinity, minHeight: 44)
                .foregroundStyle(primary ? Color.iris : .secondary)
                .background(primary ? Color.softIris : Color(uiColor: .secondarySystemBackground), in: .rect(cornerRadius: 13))
        }.buttonStyle(.plain)
    }

    private func profile(_ card: PublicCard) -> some View {
        let ink = Color.titleInk(card.equipment?.profileBackground?.first?.color) ?? .primary
        return VStack(alignment: .leading, spacing: 0) {
            ProfileBanner(id: card.coverAssetId)
            HStack(alignment: .bottom, spacing: 6) {
                Avatar(name: card.nickname, size: 64, asset: card.avatarAssetId, equipment: card.equipment, away: card.away == true)
                    .background(Circle().fill(.white).padding(-4))
                Spacer(minLength: 0)
                if let badges = card.equipment?.badges, !badges.isEmpty {
                    ViewThatFits(in: .horizontal) {
                        BadgeStrip(badges: badges).fixedSize(horizontal: true, vertical: false)
                        ScrollView(.horizontal) { BadgeStrip(badges: badges) }.scrollIndicators(.hidden)
                    }
                }
            }.padding(.horizontal, 15).padding(.top, -32)
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 7) {
                    Glyphs.label(card.nickname).font(.title2.bold()).foregroundStyle(ink).lineLimit(2)
                    if card.away == true { AwayTag() }
                }
                if let items = card.equipment?.titles, !items.isEmpty {
                    ScrollView(.horizontal) {
                        HStack(spacing: 3) { ForEach(items) { TitlePlate(item: $0, limit: 132) } }
                    }.scrollIndicators(.hidden)
                }
                if card.id != model.account?.id {
                    HStack(spacing: 10) {
                        action("消息", "message", primary: true) {
                            dismiss()
                            onOpen?()
                            model.recipients.start(id)
                        }.disabled(model.recipients.pending != nil)
                        if model.canMention(id) {
                            action("提及", "at", primary: false) {
                                dismiss()
                                onOpen?()
                                model.quickMention(id, name: card.nickname)
                            }
                        }
                    }
                }
                Divider()
                LabeledContent("成员等级", value: "Lv.\(card.level)")
                if let location = card.location {
                    LabeledContent("归属地") { Glyphs.label(location.label) }
                }
                if let version = card.clientVersion, !version.isEmpty {
                    LabeledContent("客户端") {
                        HStack(spacing: 6) { DeviceMark(version: version); Text(verbatim: version).monospacedDigit() }
                    }
                }
            }.font(.subheadline).padding(.horizontal, 16).padding(.vertical, 12)
        }
    }
}
