import SwiftUI
import ImageIO

/// The shared Rust layer supplies bounded local PNGs only. A sheet has a
/// single decoded buffer. No display link runs while the scene is inactive.
private struct ThemeArtwork: View {
    let path: String
    var animation: ThemeMotion?
    @State private var still: CGImage?
    @State private var frame: CGImage?
    @Environment(\.scenePhase) private var phase
    @Environment(\.accessibilityReduceMotion) private var reduced

    private var motion: ThemeMotion? { phase == .active && !reduced ? animation : nil }

    nonisolated private static func load(_ file: String) async -> CGImage? {
        await Task.detached(priority: .utility) {
            guard let source = CGImageSourceCreateWithURL(URL(filePath: file) as CFURL, nil),
                  let info = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
                  let width = info[kCGImagePropertyPixelWidth] as? Int, (1...2048).contains(width),
                  let height = info[kCGImagePropertyPixelHeight] as? Int, (1...2048).contains(height)
            else { return nil }
            return CGImageSourceCreateImageAtIndex(source, 0,
                [kCGImageSourceShouldCacheImmediately: true] as CFDictionary)
        }.value
    }

    var body: some View {
        GeometryReader { box in
            if let image = frame ?? still {
                Image(decorative: image, scale: 1).resizable().scaledToFill()
                    .frame(width: box.size.width, height: box.size.height).clipped()
            }
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
        .task(id: path) {
            still = nil
            let image = await Self.load(path)
            if !Task.isCancelled { still = image }
        }
        .task(id: motion) {
            frame = nil
            guard let motion, let sheet = await Self.load(motion.path),
                  motion.columns > 0, !motion.delays.isEmpty else { return }
            while !Task.isCancelled {
                for (n, delay) in motion.delays.enumerated() {
                    guard !Task.isCancelled else { return }
                    let area = CGRect(x: n % motion.columns * motion.width,
                                      y: n / motion.columns * motion.height,
                                      width: motion.width, height: motion.height)
                    guard let next = sheet.cropping(to: area) else { return }
                    frame = next
                    do { try await Task.sleep(for: .milliseconds(max(100, delay))) }
                    catch { return }
                }
            }
        }
    }
}


/// Render names and announcements directly from the permission-filtered
/// directory. Viewing another channel never changes the active call.
struct CommunityList: View {
    @Environment(Model.self) private var model
    var openSettings: () -> Void = {}
    @State private var query = ""
    @State private var preview: String?

    private var results: [Place] {
        let items = model.places ?? []
        guard !query.isEmpty else { return items }
        return items.filter { place in
            place.id != nil && (place.name.localizedCaseInsensitiveContains(query)
                || place.announcement.localizedCaseInsensitiveContains(query)
                || place.members.contains { $0.nickname.localizedCaseInsensitiveContains(query) })
        }
    }

    var body: some View {
        List {
            Section {
                HStack(spacing: 10) {
                    Bird(size: 42)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(model.host).font(.headline).lineLimit(1)
                        HStack(spacing: 6) {
                            Circle().fill(model.online ? Color.leaf : .orange).frame(width: 7, height: 7)
                            Text(model.online ? "已连接" : "正在恢复连接")
                            if let places = model.places {
                                let count = places.reduce(0) { $0 + $1.members.count }
                                Text("·  \(count) 人在语音中")
                            }
                        }.font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer()
                    if !model.inCall && model.places?.contains(where: \.canJoin) == true {
                        Button("加入语音", systemImage: "headphones") { model.join() }
                            .font(.subheadline.weight(.medium)).buttonStyle(.bordered).controlSize(.small)
                    }
                }
                .padding(.vertical, 4)
            }.listRowBackground(Color.clear).listRowInsets(.init(top: 2, leading: 1, bottom: 0, trailing: 1))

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
            if model.places == nil {
                HStack { Spacer(); ProgressView("正在同步频道"); Spacer() }.listRowBackground(Color.clear)
            } else if results.isEmpty {
                if query.isEmpty {
                    ContentUnavailableView("暂无可见频道", systemImage: "bubble.left.and.bubble.right",
                                           description: Text("下拉刷新频道列表"))
                } else { ContentUnavailableView.search(text: query) }
            } else {
                ForEach(Array(results.enumerated()), id: \.offset) { _, place in
                    if place.id == nil {
                        Text(place.name).font(.subheadline.weight(.semibold)).foregroundStyle(.secondary)
                            .accessibilityAddTraits(.isHeader)
                            .listRowBackground(Color.clear).listRowSeparator(.hidden)
                            .listRowInsets(.init(top: 14, leading: 4, bottom: 0, trailing: 4))
                    } else {
                        ChannelRow(place: place) { preview = place.instance }
                            .listRowBackground(model.room?.current == place.id ? model.theme.surface : Color(uiColor: .secondarySystemGroupedBackground))
                            .listRowInsets(.init(top: 13, leading: 14, bottom: 13, trailing: 8))
                    }
                }
            }
        }
        .scrollContentBackground(model.theme.background == nil ? .automatic : .hidden)
        .background {
            if let path = model.theme.background {
                ThemeArtwork(path: path, animation: model.theme.animations ? model.theme.motion : nil)
                    .id(path).opacity(0.13)
            }
        }
        .listSectionSpacing(10)
        .searchable(text: $query, prompt: "搜索频道、成员或公告")
        .refreshable { model.send("refresh_community") }
        .sheet(isPresented: Binding(get: { preview != nil }, set: { if !$0 { preview = nil } })) {
            PlaceInfo(instance: preview ?? "")
        }
    }
}

private struct ChannelRow: View {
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
    var body: some View {
        HStack(alignment: .center, spacing: 9) {
            HStack(alignment: .top, spacing: 12) {
                ZStack {
                    RoundedRectangle(cornerRadius: 15).fill(live ? Color.leaf.opacity(0.13) : Color.softIris)
                    if place.avatar.isEmpty {
                        Image(systemName: live ? "waveform" : place.icon)
                            .font(.title3.weight(.semibold)).foregroundStyle(live ? Color.leaf : .iris)
                    } else { Glyphs.label(place.avatar).font(.title2) }
                }.frame(width: 45, height: 45)
                VStack(alignment: .leading, spacing: 5) {
                    HStack(spacing: 6) {
                        Glyphs.label(place.name).font(.headline).lineLimit(1)
                        if live { Text("通话中").font(.caption.bold()).foregroundStyle(Color.leaf) }
                        if place.forum { Text("论坛").font(.caption).foregroundStyle(Color.iris) }
                        if !place.canBrowse { Image(systemName: "lock.fill").foregroundStyle(.secondary).font(.caption) }
                        Spacer(minLength: 0)
                        if let count = place.mentions, count > 0 {
                            Text("@\(count)").font(.caption.bold()).foregroundStyle(Color.iris)
                        }
                        if place.unread > 0 {
                            Text(place.unread >= 100 ? "99+" : "\(place.unread)")
                                .monospacedDigit().font(.caption2.bold()).foregroundStyle(.white)
                                .padding(.horizontal, 6).frame(minHeight: 19).background(Color.iris, in: .capsule)
                        }
                    }
                    if !place.announcement.isEmpty {
                        Label { Glyphs.label(place.announcement).lineLimit(2) } icon: { Image(systemName: "megaphone") }
                            .font(.footnote).foregroundStyle(Color.iris)
                    }
                    if !place.latest.isEmpty {
                        Glyphs.label(place.latest).lineLimit(1).font(.subheadline).foregroundStyle(.secondary)
                    } else if place.members.isEmpty {
                        Text(!place.canBrowse ? "仅限频道内成员" : place.voiceOnly ? "纯语音" :
                            place.forum ? "还没有帖子" : "暂无消息").font(.subheadline).foregroundStyle(.secondary)
                    }
                    if !place.members.isEmpty {
                        HStack(spacing: 5) {
                            Label("\(place.members.count)", systemImage: "person.2.fill").fixedSize()
                            Text(place.members.prefix(6).map(\.nickname).joined(separator: "、")).lineLimit(1)
                        }.font(.caption).foregroundStyle(live ? Color.leaf : .secondary)
                    }
                }
            }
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
            .contextMenu {
                if !place.direct { Button("频道信息", systemImage: "info.circle", action: info) }
                if canCall { Button(live ? "当前通话" : "加入语音", systemImage: "headphones", action: call) }
            }

            Button {
                if place.direct { open() } else if canCall { call() } else { info() }
            } label: {
                Image(systemName: place.direct ? "chevron.right" : canCall ? (live ? "waveform.circle.fill" : "headphones") : "info.circle")
                    .foregroundStyle(live ? Color.leaf : .secondary)
                    .frame(width: 44, height: 44).contentShape(.circle)
            }
            .buttonStyle(.borderless)
            .accessibilityLabel(place.direct ? "打开私聊" : canCall ? (live ? "查看当前通话" : "加入\(place.name)语音") : "频道信息")
        }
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
