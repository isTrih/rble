import SwiftUI

struct Lounge: View {
    @Environment(Model.self) private var model
    @State private var settings = false

    var body: some View {
        @Bindable var state = model
        @Bindable var library = model.library
        NavigationStack(path: $state.path) {
            CommunityList { settings = true }
                .navigationTitle(model.online ? "会话" : "正在连接…")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .topBarTrailing) { AwayButton() }
                    ToolbarItem(placement: .topBarLeading) {
                        Menu {
                            Section(model.host) {
                                Button("我的设置", systemImage: "person.crop.circle") { settings = true }
                                if !model.inCall && model.places?.contains(where: \.canJoin) == true {
                                    Button("加入默认语音", systemImage: "headphones") { model.join() }
                                }
                                if model.files.enabled {
                                    Button(library.busy ? "文件传输中" : "服务器文件", systemImage: "folder") {
                                        library.show()
                                    }
                                }
                                if model.account?.manages == true {
                                    Button("管理中心", systemImage: "shield.lefthalf.filled") { model.showAdmin = true }
                                }
                            }
                        } label: {
                            Avatar(name: model.account?.nickname ?? "", size: 32, asset: model.account?.avatarAssetId, equipment: model.account?.equipment)
                                .overlay(alignment: .bottomTrailing) {
                                    if library.busy {
                                        Image(systemName: "arrow.up.arrow.down.circle.fill")
                                            .font(.caption).symbolRenderingMode(.palette).foregroundStyle(.white, Color.iris)
                                    }
                                }
                        }.accessibilityLabel("主菜单")
                    }
                }
                .navigationDestination(for: Destination.self) { destination in
                    ChannelScreen(destination: destination)
                }
        }
        // Keep one stable AVKit source across pushes, without reserving a
        // second navigation bar or stealing touches from the conversation.
        .overlay(alignment: .top) {
            CallPictureSource().frame(width: 160, height: 44).allowsHitTesting(false)
        }
        .overlay { CallOverlay() }
        .sheet(isPresented: $library.presented) { FileBrowser() }
        .sheet(isPresented: $settings) { SettingsPage() }
        .sheet(isPresented: $state.showAdmin) { SettingsPage(managing: true) }
        .sheet(isPresented: $state.callSheet) { CallSheet().withNotices() }
    }
}

private struct ChannelScreen: View {
    @Environment(Model.self) private var model
    let destination: Destination
    @State private var pins = false
    @State private var info = false
    @State private var discussions = false

    var body: some View {
        let place = model.places?.first { $0.instance == destination.instance }
        VStack(spacing: 0) {
            if let page = model.timeline, page.channel.instance == destination.instance, page.topic?.id == destination.topic {
                if model.finding {
                    MessageFindBar()
                } else if let topic = page.topic {
                    TopicHeader(topic: topic, access: page.access)
                } else if let place, !place.announcement.isEmpty, page.pins.isEmpty || place.forum || place.voiceOnly {
                    Button { info = true } label: {
                        Label { Glyphs.label(place.announcement).lineLimit(1) } icon: { Image(systemName: "megaphone") }
                            .font(.footnote.weight(.medium)).frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    }.padding(.horizontal).background(Color.softIris)
                }
                if page.channel.profile.voiceOnly {
                    if let room = model.room, room.current == destination.channel {
                        MemberList(room: room)
                    } else {
                        List {
                            Button("加入语音", systemImage: "headphones") { model.join(destination.channel) }
                                .disabled(place?.canJoin != true)
                            Section("语音中 · \(place?.members.count ?? 0) 人") {
                                ForEach(place?.members ?? []) { peer in
                                    OccupantRow(peer: peer)
                                }
                            }
                        }
                    }
                } else if place?.forum == true && destination.topic == nil {
                    ForumList(page: page)
                } else {
                    if !model.finding, let first = page.pins.first {
                        Button {
                            pins = true
                        } label: {
                            HStack {
                                Image(systemName: "pin.fill")
                                Text(first.summary).lineLimit(1)
                                Spacer()
                                Text("\(page.pins.count)").monospacedDigit()
                                Image(systemName: "chevron.right").font(.caption2)
                            }.padding(.horizontal).frame(minHeight: 44)
                        }.font(.subheadline).background(Color.softIris)
                    }
                    Conversation(page: page).id(destination)
                    if let topic = page.topic, topic.archived || topic.locked {
                        Label(topic.archived ? "已归档" : "已锁定", systemImage: "lock.fill")
                            .font(.footnote).foregroundStyle(.secondary).padding()
                    }
                }
            } else {
                Spacer()
                ProgressView()
                Spacer()
            }
        }
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .principal) {
                Button { info = true } label: {
                    VStack(spacing: 1) {
                        Glyphs.label(destination.topic == nil ? place?.name ?? "频道" : "帖子详情")
                            .font(.headline).lineLimit(1)
                        if let place, let subtitle = subtitle(place) {
                            Text(subtitle).font(.caption).lineLimit(1)
                                .foregroundStyle(model.room?.current == place.id ? Color.leaf : .secondary)
                        }
                    }
                    .frame(maxHeight: 44).contentShape(.rect)
                }.buttonStyle(.plain).accessibilityHint("打开频道信息")
            }
            if model.inCall {
                ToolbarItem(placement: .topBarLeading) {
                    Button("当前通话", systemImage: model.connected ? "waveform" : "arrow.triangle.2.circlepath") {
                        model.callSheet = true
                    }.tint(model.connected ? Color.leaf : .orange)
                        .accessibilityValue(model.visit?.name ?? model.status)
                        .accessibilityIdentifier("call-handle")
                }
            }
            ToolbarItemGroup(placement: .topBarTrailing) {
                if model.inCall {
                    if model.audio.pushToTalk && model.connected && !model.audio.muted {
                        PushToTalk(compact: true, iconOnly: true).frame(width: 44, height: 44)
                    } else {
                        Button(model.audio.muted ? "打开麦克风" : "关闭麦克风",
                               systemImage: model.audio.muted ? "mic.slash.fill" : "mic.fill") {
                            model.setMuted(!model.audio.muted)
                        }
                        .tint(model.audio.muted ? Color.secondary : .leaf)
                        .disabled(!model.connected || model.interrupted || model.openingMic || model.switchingDevice)
                    }
                } else if place?.canJoin == true {
                    Button("加入语音", systemImage: "headphones") { model.join(destination.channel) }
                }
                if let place { Menu("更多频道操作", systemImage: "ellipsis") { channelActions(place) } }
            }
        }
        .onChange(of: model.path) { _, _ in
            pins = false
            info = false
            discussions = false
        }
        .sheet(isPresented: $info) { PlaceInfo(instance: destination.instance) }
        .sheet(isPresented: $discussions) {
            NavigationStack {
                if let page = model.timeline {
                    ForumList(page: page, showNew: false) { discussions = false }.navigationTitle("子话题")
                }
            }.withNotices()
        }
        .sheet(isPresented: $pins) {
            NavigationStack {
                ScrollView {
                    LazyVStack(spacing: 20) {
                        if let page = model.timeline {
                            ForEach(page.pins) { post in
                                MessageRow(post: post, access: page.access, dismiss: { pins = false })
                                Button("查看原消息", systemImage: "arrow.turn.down.right") {
                                    if model.messageAction(["kind": "locate", "id": post.id]) { pins = false }
                                }.buttonStyle(.borderless)
                            }
                        }
                    }.padding()
                }
                .navigationTitle("频道置顶").navigationBarTitleDisplayMode(.inline)
                .toolbar { Button("完成") { pins = false } }
            }.withNotices()
        }
        .onChange(of: model.timeline?.pins.isEmpty) { _, empty in if empty != false { pins = false } }
        #if DEBUG && targetEnvironment(simulator)
        .onAppear {
            if let topic = destination.topic { DebugChecks.visibleTopic = topic }
        }
        .onDisappear {
            if DebugChecks.visibleTopic == destination.topic { DebugChecks.visibleTopic = nil }
        }
        #endif
    }

    private func subtitle(_ place: Place) -> String? {
        if destination.topic != nil { return place.name }
        if place.direct { return place.peerAway == true ? "暂离" : nil }
        if place.forum { return nil }
        if let room = model.room, room.current == place.id {
            let speaking = room.participants.filter { model.talking.contains($0.session) }.prefix(2).map(\.display)
            if !speaking.isEmpty { return speaking.joined(separator: "、") + " 正在说话" }
            return "语音中 · \(room.participants.count) 人"
        }
        return place.members.isEmpty ? (place.voiceOnly ? "纯语音" : "频道") : "\(place.members.count) 人在语音中"
    }

    @ViewBuilder private func channelActions(_ place: Place) -> some View {
        if model.inCall && place.canJoin && model.room?.current != destination.channel {
            Button("切换语音到此频道", systemImage: "headphones") { model.join(destination.channel) }
        }
        if !place.voiceOnly && (!place.forum || destination.topic != nil) && model.timeline != nil && !model.finding {
            Button("查找已加载的消息", systemImage: "magnifyingglass") { model.finding = true }
                .keyboardShortcut("f", modifiers: .command)
        }
        if !place.forum && destination.topic == nil && model.timeline?.topics.isEmpty == false {
            Button("子话题", systemImage: "bubble.left.and.bubble.right") { discussions = true }
        }
        if model.files.enabled && place.canBrowse && !place.direct {
            Button("频道文件", systemImage: "folder") { model.library.show(destination.instance) }
        }
        Button("频道信息", systemImage: "info.circle") { info = true }
    }
}

struct LinkBadge: View {
    @Environment(Model.self) private var model
    let quality: VoiceLink?
    var body: some View {
        if model.theme.memberQuality, let quality {
            Text("\(quality.rttMs) ms").font(.caption.weight(.semibold)).monospacedDigit()
                .foregroundStyle(quality.grade == "good" ? Color.leaf :
                                 quality.grade == "fair" ? Color(red: 0.56, green: 0.32, blue: 0.04) : Color.red)
                .fixedSize().accessibilityLabel(quality.detail)
        }
    }
}

struct OccupantRow: View {
    let peer: Place.Occupant
    @State private var expanded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Avatar(name: peer.nickname, size: 36, asset: peer.portrait?.avatarAssetId,
                       equipment: peer.portrait?.equipment, recipient: peer.id)
                Button { expanded.toggle() } label: {
                    HStack {
                        Glyphs.label(peer.nickname).lineLimit(1)
                        if peer.away == true { AwayTag() }
                        DeviceMark(peer.platform)
                        Spacer()
                        LinkBadge(quality: peer.quality)
                    }.contentShape(Rectangle())
                }.buttonStyle(.plain)
                ParticipantActions(member: peer)
            }
            if expanded, let q = peer.quality { Text(q.detail).font(.caption).foregroundStyle(.secondary) }
        }
    }
}

struct MemberList: View {
    @Environment(Model.self) private var model
    let room: Room

    var body: some View {
        let links = model.places?.first { $0.id == room.current }?.members ?? []
        List(room.participants) { peer in
            let occupant = links.first { $0.id == peer.userId }
            HStack(spacing: 10) {
                Avatar(name: peer.display, talking: model.talking.contains(peer.id),
                       asset: occupant?.portrait?.avatarAssetId ?? peer.avatarAssetId,
                       equipment: occupant?.portrait?.equipment ?? peer.equipment, recipient: peer.userId)
                NavigationLink {
                    PeerPage(session: peer.id)
                } label: {
                    HStack(spacing: 8) {
                    VStack(alignment: .leading, spacing: 3) {
                        HStack(spacing: 5) {
                            Glyphs.label(peer.display).font(.headline).lineLimit(1)
                            if occupant?.away == true { AwayTag() }
                            DeviceMark(occupant?.platform)
                            if peer.id == room.session { Text("我").font(.caption).foregroundStyle(.secondary) }
                        }
                        Nameplate(equipment: peer.equipment)
                        if !peer.location.isEmpty {
                            Glyphs.label(peer.location).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                    Spacer()
                    LinkBadge(quality: occupant?.quality)
                    let quiet = peer.muted || peer.selfMuted || peer.suppressed
                    let deaf = peer.deafened || peer.selfDeafened
                    let speaking = !quiet && !deaf && model.talking.contains(peer.id)
                    Image(systemName: deaf ? "speaker.slash.fill" : quiet ? "mic.slash.fill" : speaking ? "waveform" : "mic")
                        .foregroundStyle(speaking ? Color.leaf : .secondary)
                        .frame(width: 21, height: 21)
                        .accessibilityLabel(deaf ? "扬声器已关闭" : quiet ? "已闭麦" : speaking ? "正在说话" : "麦克风已打开")
                    }.padding(.vertical, 5)
                }.buttonStyle(.plain)
                if let occupant { ParticipantActions(member: occupant) }
            }
        }.listStyle(.plain)
    }
}

private struct PeerPage: View {
    @Environment(Model.self) private var model
    let session: UInt32
    @State private var volume: Double?
    var body: some View {
        Form {
            if let room = model.room, let member = room.participants.first(where: { $0.id == session }) {
                Section {
                    HStack(spacing: 14) {
                        Avatar(name: member.display, talking: model.talking.contains(session), size: 60, asset: member.avatarAssetId, equipment: member.equipment, recipient: member.userId)
                        VStack(alignment: .leading, spacing: 4) {
                            Glyphs.label(member.display).font(.headline)
                            Text("@\(member.username)").font(.callout)
                            if !member.location.isEmpty { Glyphs.label(member.location).font(.subheadline) }
                        }
                    }
                    .foregroundStyle(Color.titleInk(member.equipment?.profileBackground?.first?.color) ?? .primary)
                    .listRowBackground(DecorationReader(key: member.equipment?.profileBackground?.first?.art) { skin in
                        ZStack {
                            Color(uiColor: .secondarySystemGroupedBackground)
                            if let skin { ArtworkView(art: skin.base, cover: true) }
                        }
                    })
                    if let title = member.equipment?.title?.first, title.text != nil {
                        LabeledContent("头衔") { TitlePlate(item: title) }
                    }
                    if let level = member.level { LabeledContent("等级", value: "\(level)") }
                    if let quality = model.places?.first(where: { $0.id == room.current })?
                        .members.first(where: { $0.id == member.userId })?.quality {
                        LabeledContent("语音连接", value: quality.detail)
                    }
                }
                if let badges = member.equipment?.badges, !badges.isEmpty {
                    Section("徽章") {
                        ForEach(badges) { badge in
                            if let text = badge.text {
                                Label { Glyphs.label(text) } icon: {
                                    Emblem(key: badge.art, size: 24)
                                }
                            }
                        }
                    }
                }
                if let id = member.userId {
                    if member.id != room.session {
                        Section("收听音量") {
                            let percent = volume ?? Double(member.volume)
                            LabeledContent("音量", value: "\(Int(percent))%")
                            Slider(value: Binding(get: { percent }, set: { volume = $0 }), in: 0...200, step: 5) { editing in
                                if !editing, let volume {
                                    model.send("level", ["member": id, "percent": Int(volume)])
                                    self.volume = nil
                                }
                            }
                            Button("恢复 100%") { model.send("level", ["member": id, "percent": 100]) }
                        }
                    }
                    if model.account?.canReadConnections == true || model.account?.id == id {
                        NavigationLink("连接记录") { ConnectionHistory(user: id) }
                    }
                }
            } else { Text("此成员已离开频道。") }
        }.navigationTitle("成员资料").navigationBarTitleDisplayMode(.inline)
    }
}

struct OutputMenu: View {
    @Environment(Model.self) private var model
    var input = false
    private var name: String { input ? (model.inputDevice?.label ?? "未启用") : model.route.name }
    var body: some View {
        Menu {
            ForEach(model.callDevices) { device in
                Button(device.label, systemImage: model.usingDevice(device) ? "checkmark" : "headphones") {
                    model.selectDevice(.device(device))
                }
            }
            if !model.callDevices.contains(where: \.handsFree) {
                Button("蓝牙耳机", systemImage: "headphones") { model.selectDevice(.bluetooth) }
            }
            if input {
                Button("内置麦克风", systemImage: model.inputDevice?.type == .builtInMic ? "checkmark" : "mic") {
                    model.selectOutput(model.route == .receiver ? false : model.route == .speaker || model.defaultSpeaker)
                }
            } else {
                Button("扬声器", systemImage: model.route == .speaker ? "checkmark" : "speaker.wave.2") {
                    model.selectOutput(true)
                }
                if UIDevice.current.userInterfaceIdiom == .phone {
                    Button("听筒", systemImage: model.route == .receiver ? "checkmark" : "iphone") {
                        model.selectOutput(false)
                    }
                }
            }
            Button("自动选择（耳机优先）", systemImage: "headphones") { model.selectOutput(nil) }
        } label: {
            HStack(spacing: 8) {
                Label(model.switchingDevice ? "正在切换…" : name, systemImage: input ? "mic" : model.route.icon).lineLimit(1)
                Image(systemName: "chevron.up.chevron.down").font(.caption)
            }.frame(minHeight: 44)
        }
        .disabled(model.interrupted || !model.connected || model.switchingDevice || model.openingMic)
        .accessibilityLabel(input ? "通话麦克风" : "通话输出")
        .accessibilityValue(name)
        .onAppear { model.inputsChanged() }
        .accessibilityIdentifier(input ? "call-input" : "call-output")
    }
}

struct VoiceBar: View {
    @Environment(Model.self) private var model
    var body: some View {
        VStack(spacing: 4) {
            if model.interrupted {
                Button("恢复通话音频", systemImage: "speaker.wave.2") { model.restoreAudio(manual: true) }
                    .font(.subheadline.weight(.medium)).frame(minHeight: 44)
            } else if model.pausedAfterUnplug {
                Button("音频已暂停，恢复收听", systemImage: "speaker.wave.2") { model.toggleOutput() }
                    .font(.subheadline.weight(.medium)).frame(minHeight: 44)
            } else if model.microphone.denied {
                Button("前往设置允许使用麦克风", systemImage: "gear") { model.microphone.settings() }
                    .font(.subheadline.weight(.medium)).frame(minHeight: 44)
            } else if model.audioNeedsRetry {
                Button("重新接通音频", systemImage: "arrow.clockwise") {
                    model.restoreAudio(manual: true)
                }.font(.subheadline.weight(.medium)).frame(minHeight: 44)
            }
            if !model.interrupted {
                HStack {
                    Text("通话设备").foregroundStyle(.secondary)
                    Spacer()
                    OutputMenu()
                }.font(.subheadline.weight(.medium))
            }
            HStack(spacing: 10) {
                Button(model.audio.muted ? "打开麦克风" : "关闭麦克风",
                       systemImage: model.audio.muted ? "mic.slash.fill" : "mic.fill") {
                    model.setMuted(!model.audio.muted)
                }.tint(model.audio.muted ? Color.secondary : .leaf)
                    .disabled(model.interrupted || model.microphone.pending || model.openingMic || model.switchingDevice)
                Button(model.outputMuted ? "打开声音" : "关闭声音",
                       systemImage: model.outputMuted ? "speaker.slash.fill" : "speaker.wave.2.fill") {
                    model.toggleOutput()
                }.tint(model.outputMuted ? Color.secondary : .iris)
                if model.audio.pushToTalk {
                    PushToTalk()
                } else {
                    Spacer()
                    Text(model.audio.muted ? "已闭麦" : model.sound.speaking ? "正在说话" : "自由说话")
                        .font(.caption.weight(.medium)).foregroundStyle(model.sound.speaking ? Color.leaf : .secondary)
                    Spacer()
                }
                Button("离开语音", systemImage: "phone.down.fill", role: .destructive) { model.leave() }
                    .rbleButtonStyle(prominent: true).tint(.red)
            }
            .controlSize(.large).labelStyle(.iconOnly).rbleButtonStyle()
        }
        .padding(.horizontal).padding(.vertical, 8)
        .background(.bar)
    }
}
