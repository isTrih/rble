import SwiftUI

private enum InboxFilter: String, CaseIterable {
    case all = "消息", unread = "未读", voice = "语音"

    func includes(_ place: Place) -> Bool {
        switch self {
        case .all: place.id != nil
        case .unread: place.unread > 0 || (place.mentions ?? 0) > 0
        case .voice: place.id != nil && !place.direct && !place.forum && (place.canJoin || !place.members.isEmpty)
        }
    }
}

/// Render names and announcements directly from the permission-filtered
/// directory. Viewing another channel never changes the active call.
struct CommunityList: View {
    @Environment(Model.self) private var model
    var openSettings: () -> Void = {}
    @State private var query = ""
    @State private var filter = InboxFilter.all
    @State private var preview: String?
    @State private var findingMember = false

    private var results: [(key: String, place: Place)] {
        let items = model.places ?? []
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        var results = [(key: String, place: Place)]()
        var heading: (String, Place)?
        for (index, place) in items.enumerated() {
            if place.id == nil {
                heading = filter == .all ? ("section-\(index)", place) : nil
                continue
            }
            guard filter.includes(place) else { continue }
            if !needle.isEmpty && ![place.name, place.announcement, place.excerpt].contains(where: {
                $0.localizedCaseInsensitiveContains(needle)
            }) && !place.members.contains(where: { $0.nickname.localizedCaseInsensitiveContains(needle) }) {
                continue
            }
            if let section = heading { results.append(section); heading = nil }
            results.append((place.instance, place))
        }
        if filter != .all { results.sort { ($0.place.latestId ?? 0) > ($1.place.latestId ?? 0) } }
        return results
    }

    var body: some View {
        List {
            if let banner = model.theme.splash {
                ThemeArtwork(path: banner).id(banner)
                    .frame(height: 112).listRowInsets(EdgeInsets())
            }
            if !model.theme.welcome.isEmpty {
                Text(verbatim: model.theme.welcome)
                    .font(.subheadline.weight(.medium))
                    .fixedSize(horizontal: false, vertical: true)
                    .listRowBackground(model.theme.surface)
            }
            if model.theme.iconUpdateRequired {
                Label("当前图标库较旧，请在 TestFlight 检查更新。", systemImage: "arrow.down.app")
                    .font(.footnote).foregroundStyle(.secondary)
            }
            if let shortcuts = model.theme.shortcuts {
                ForEach(shortcuts, id: \.self) { shortcut in
                    switch shortcut {
                    case "files" where model.files.enabled:
                        Button("服务器文件", systemImage: "folder") { model.library.show() }
                    case "administration" where model.account?.manages == true:
                        Button("管理中心", systemImage: "shield") { model.showAdmin = true }
                    case "sound":
                        NavigationLink { SoundPreferences() } label: { Label("语音设置", systemImage: "waveform") }
                    case "profile":
                        Button("个人资料", systemImage: "person.circle", action: openSettings)
                    default: EmptyView()
                    }
                }
            }
            Picker("会话筛选", selection: $filter) {
                ForEach(InboxFilter.allCases, id: \.self) { choice in
                    Text(choice.rawValue).tag(choice)
                }
            }.pickerStyle(.segmented)
                .listRowInsets(.init(top: 4, leading: 16, bottom: 6, trailing: 16))
                .listRowBackground(Color.clear).listRowSeparator(.hidden)
            if !query.isEmpty {
                Button("查找社区成员", systemImage: "person.crop.circle.badge.magnifyingglass") { findingMember = true }
            }
            let rows = results
            if model.places == nil {
                HStack { Spacer(); ProgressView("正在同步频道"); Spacer() }.listRowBackground(Color.clear)
            } else if rows.isEmpty {
                if query.isEmpty {
                    ContentUnavailableView(filter == .unread ? "没有未读消息" : "暂无\(filter == .all ? "" : filter.rawValue)会话",
                                           systemImage: filter == .unread ? "checkmark.circle" : "bubble.left.and.bubble.right")
                } else { ContentUnavailableView.search(text: query) }
            } else {
                ForEach(rows, id: \.key) { item in
                    let place = item.place
                    if place.id == nil {
                        Text(place.name).font(.subheadline.weight(.semibold)).foregroundStyle(.secondary)
                            .accessibilityAddTraits(.isHeader)
                            .listRowBackground(Color.clear).listRowSeparator(.hidden)
                            .listRowInsets(.init(top: 12, leading: 16, bottom: 0, trailing: 16))
                    } else {
                        ChannelRow(place: place) { preview = place.instance }
                            .listRowBackground(Color.clear)
                            .listRowInsets(.init(top: 10, leading: 16, bottom: 10, trailing: 16))
                            .alignmentGuide(.listRowSeparatorLeading) { _ in 62 }
                    }
                }
            }
        }
        .scrollContentBackground(model.theme.background == nil && model.account?.equipment?.uiBackground?.first?.art == nil ? .automatic : .hidden)
        .background {
            DecorationReader(key: model.account?.equipment?.uiBackground?.first?.art) { skin in
                if let skin {
                    ArtworkView(art: skin.base, cover: true).opacity(0.13)
                } else if let path = model.theme.background {
                    ThemeArtwork(path: path, animation: model.theme.animations ? model.theme.motion : nil)
                        .id(path).opacity(0.13)
                }
            }
        }
        .listStyle(.plain)
        .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always), prompt: "搜索会话、成员或公告")
        .refreshable { model.send("refresh_community") }
        .sheet(isPresented: $findingMember) { NewConversation(query: query).withNotices() }
        .onChange(of: model.path) { _, _ in preview = nil }
        .sheet(isPresented: Binding(get: { preview != nil }, set: { if !$0 { preview = nil } })) {
            PlaceInfo(instance: preview ?? "")
        }
    }
}

private struct ChannelRow: View {
    @State private var stackBudget = 88
    @Environment(Model.self) private var model
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    let place: Place
    let info: () -> Void
    private var live: Bool { model.room?.current == place.id }
    private var canCall: Bool {
        place.canJoin && model.room?.navigation.first(where: { $0.id == place.id })?.canEnter != false
    }
    private func open() {
        if place.canBrowse { model.browse(place, topic: place.mentionTopic) } else { info() }
    }
    private func call() {
        if live { model.callSheet = true }
        else if canCall { model.join(place.id) }
        else { open() }
    }
    private var summary: String {
        if !place.canBrowse { return "仅限频道内成员" }
        if !place.latest.isEmpty { return place.excerpt }
        if !place.members.isEmpty {
            return place.members.prefix(5).map { $0.nickname + ($0.away == true ? "（暂离）" : "") }.joined(separator: "、")
        }
        if !place.announcement.isEmpty { return place.announcement }
        if place.voiceOnly { return "纯语音" }
        return place.forum ? "还没有帖子" : "暂无消息"
    }

    private var mark: some View {
        let tint: Color = live ? .leaf : place.direct ? .indigo : .iris
        return ZStack {
            Circle().fill(tint.opacity(0.12))
            if place.direct {
                Avatar(name: place.name, size: 50, asset: place.portrait?.avatarAssetId, equipment: place.portrait?.equipment, recipient: place.peerId, away: place.peerAway == true)
            } else {
                ChannelMark(id: place.iconUploadId, emoji: place.avatar, size: 50, symbol: place.icon, tint: tint)
            }
        }
        .frame(width: 50, height: 50)
        .overlay(alignment: .bottomTrailing) {
            if live {
                Image(systemName: "waveform").font(.caption2.bold()).foregroundStyle(.white)
                    .frame(width: 19, height: 19).background(Color.leaf, in: .circle)
                    .overlay(Circle().stroke(.white, lineWidth: 2))
            }
        }
    }

    private var details: some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 6) {
                Glyphs.label(place.name).font(.headline).lineLimit(1)
                if place.peerAway == true { AwayTag() }
                if !place.canBrowse {
                    Image(systemName: "lock.fill").font(.caption).foregroundStyle(.secondary)
                }
                Spacer(minLength: 0)
                if let activity = place.activity {
                    Text(activity).font(.caption).monospacedDigit()
                        .foregroundStyle(place.unread > 0 ? Color.iris : .secondary)
                        .lineLimit(1).fixedSize()
                }
            }
            HStack(spacing: 5) {
                if place.canBrowse && !place.voiceOnly && model.hasDraft(in: place.instance) {
                    Text("草稿").foregroundStyle(Color.red).fixedSize()
                }
                Glyphs.label(summary).foregroundStyle(.secondary).lineLimit(1)
                Spacer(minLength: 0)
                if !place.members.isEmpty && !place.direct {
                    VoiceStack(members: place.members, budget: stackBudget - (place.unread > 0 ? 27 : 0)
                               - ((place.mentions ?? 0) > 0 ? 30 : 0))
                }
                if let count = place.mentions, count > 0 {
                    Text("@\(count)").font(.caption.bold()).foregroundStyle(Color.iris).fixedSize()
                }
                if place.unread > 0 {
                    Text(place.unread >= 100 ? "99+" : "\(place.unread)")
                        .monospacedDigit().font(.caption.bold()).foregroundStyle(.white)
                        .padding(.horizontal, 6).frame(minWidth: 21, minHeight: 21).background(Color.iris, in: .capsule)
                        .fixedSize()
                }
            }.font(.subheadline)
        }
    }

    var body: some View {
        HStack(spacing: 12) {
            if place.direct { mark }
            else { Button(action: info) { mark }.buttonStyle(.plain).accessibilityLabel("\(place.name)频道信息") }
            details
                .onGeometryChange(for: Int.self) { Int($0.size.width * 0.42) } action: { stackBudget = $0 }
                .contentShape(.rect)
                .gesture(TapGesture(count: 2).exclusively(before: TapGesture()).onEnded { result in
                    switch result {
                    case .first: if voiceOver { open() } else { call() }
                    case .second: open()
                    }
                })
                .accessibilityElement(children: .combine)
                .accessibilityAddTraits(.isButton)
                .accessibilityAction { open() }
                .accessibilityAction(named: "频道信息") { info() }
                .accessibilityActions {
                    if canCall { Button(live ? "查看当前通话" : "加入语音", action: call) }
                }
        }
        .listRowBackground(place.peerAway == true ? Color.orange.opacity(0.12) : nil)
        .contextMenu {
            if !place.direct { Button("频道信息", systemImage: "info.circle", action: info) }
            if canCall { Button(live ? "当前通话" : "加入语音", systemImage: "headphones", action: call) }
        }
        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
            if canCall {
                Button(live ? "通话" : "加入语音", systemImage: "headphones", action: call).tint(Color.leaf)
            }
            if !place.direct { Button("详情", systemImage: "info.circle", action: info).tint(Color.iris) }
        }
    }
}

struct ChannelMark: View {
    let id: Int64?
    let emoji: String
    var size: CGFloat
    var symbol = "number"
    var tint: Color = .iris

    var body: some View {
        ZStack {
            Circle().fill(tint.opacity(0.10))
            if emoji.isEmpty {
                Image(systemName: symbol).font(.system(size: size * 0.42, weight: .medium)).foregroundStyle(tint)
            } else {
                Glyphs.label(emoji).font(.system(size: size * 0.5)).lineLimit(1)
            }
            if let id, id > 0 {
                LocalPicture(key: PictureKey(kind: "channel_icon", id: id), fill: true)
                    .frame(width: size, height: size).clipShape(.circle).id(id)
            }
        }.frame(width: size, height: size).accessibilityHidden(true)
    }
}

private struct VoiceStack: View {
    let members: [Place.Occupant]
    let budget: Int
    var body: some View {
        let allFit = members.count * 16 + 7 <= budget
        let shown = min(8, members.count, allFit ? members.count : max(1, (budget - 29) / 16))
        HStack(spacing: -7) {
            ForEach(members.prefix(shown)) { member in
                Avatar(name: member.nickname, size: 23, asset: member.portrait?.avatarAssetId,
                       equipment: member.portrait?.equipment, compact: true)
                    .background(.white, in: .circle).overlay(Circle().stroke(.white, lineWidth: 1.5))
            }
            if members.count > shown {
                Text("+\(members.count - shown)").monospacedDigit().font(.caption2.weight(.semibold))
                    .foregroundStyle(Color(uiColor: .darkGray)).padding(.horizontal, 5)
                    .frame(minWidth: 24, minHeight: 24)
                    .background(Color(uiColor: .systemGray5), in: .capsule)
                    .overlay(Capsule().stroke(.white, lineWidth: 1.5))
            }
        }.fixedSize().accessibilityElement(children: .ignore).accessibilityLabel("语音中 \(members.count) 人")
    }
}

struct PlaceInfo: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    let instance: String
    var body: some View {
        NavigationStack {
            if let place = model.places?.first(where: { $0.instance == instance }) {
                List {
                    if !place.direct {
                        HStack(spacing: 14) {
                            ChannelMark(id: place.iconUploadId, emoji: place.avatar, size: 56, symbol: place.icon)
                            Glyphs.label(place.name).font(.headline)
                        }
                    }
                    if !place.announcement.isEmpty { Section("公告") { Glyphs.label(place.announcement) } }
                    if !place.description.isEmpty { Section("介绍") { Glyphs.label(place.description) } }
                    if !place.direct && !place.forum && place.canBrowse {
                        Section("语音中 · \(place.members.count) 人") {
                            if place.members.isEmpty { Text("暂无成员").foregroundStyle(.secondary) }
                            ForEach(place.members) { member in
                                OccupantRow(peer: member)
                            }
                        }
                    }
                    if place.canJoin {
                        Button(model.room?.current == place.id ? "当前通话" : "加入语音", systemImage: "headphones") {
                            dismiss()
                            if model.room?.current == place.id { model.callSheet = true } else { model.join(place.id) }
                        }
                    }
                    if place.canBrowse && !place.voiceOnly {
                        Button(place.forum ? "查看帖子" : "查看消息", systemImage: "bubble.left") {
                            dismiss(); model.browse(place)
                        }
                    }
                }.navigationTitle(place.name).navigationBarTitleDisplayMode(.inline)
                    .toolbar { Button("完成") { dismiss() } }
            } else { ContentUnavailableView("频道不可用", systemImage: "lock") }
        }.presentationDetents([.medium, .large]).withNotices()
    }
}
