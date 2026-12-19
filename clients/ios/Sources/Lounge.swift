import SwiftUI

struct Lounge: View {
    @Environment(Model.self) private var model
    @State private var settings = false
    @State private var switching = false
    @State private var members = false
    @State private var pins = false
    @State private var showingInfo = false

    var body: some View {
        NavigationStack {
            Group {
                if let room = model.room {
                    VStack(spacing: 0) {
                        if let visit = model.visit {
                            CallBanner(visit: visit, room: room) { showingInfo = true }
                        }
                        if let page = model.timeline, page.channel.id == room.current {
                            if page.channel.profile.voiceOnly {
                                MemberList(room: room)
                            } else {
                                if !page.pins.isEmpty {
                                    Button {
                                        pins = true
                                    } label: {
                                        HStack {
                                            Image(systemName: "pin.fill")
                                            Text(page.pins.first?.summary ?? "频道置顶").lineLimit(1)
                                            Spacer()
                                            Text("\(page.pins.count)").monospacedDigit()
                                            Image(systemName: "chevron.right").font(.caption2)
                                        }.padding(.horizontal).frame(minHeight: 44)
                                    }.font(.subheadline).background(Color.softIris)
                                }
                                Conversation(page: page).id(page.channel.instance)
                            }
                        } else {
                            MemberList(room: room)
                        }
                    }
                    .safeAreaInset(edge: .bottom, spacing: 0) { VoiceBar() }
                } else {
                    Disconnected()
                }
            }
            .navigationTitle("Rble")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                if model.connected {
                    ToolbarItem(placement: .topBarLeading) {
                        Button("切换频道", systemImage: "sidebar.left") { switching = true }
                    }
                    ToolbarItem(placement: .topBarTrailing) {
                        Button("频道成员", systemImage: "person.2") { members = true }
                    }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button("我的设置", systemImage: "person.crop.circle") { settings = true }
                }
            }
            .sheet(isPresented: $settings) { SettingsPage() }
            .sheet(isPresented: $switching) { ChannelPicker().privacyShield() }
            .sheet(isPresented: $members) {
                NavigationStack {
                    if let room = model.room {
                        MemberList(room: room).navigationTitle("频道成员 · \(room.participants.count)")
                            .navigationBarTitleDisplayMode(.inline)
                            .toolbar { Button("完成") { members = false } }
                    }
                }
                .privacyShield()
            }
            .sheet(isPresented: $pins) {
                NavigationStack {
                    ScrollView {
                        LazyVStack(spacing: 20) {
                            if let page = model.timeline {
                                ForEach(page.pins) { post in
                                    MessageRow(post: post, access: page.access, dismiss: { pins = false })
                                }
                            }
                        }.padding()
                    }
                    .navigationTitle("频道置顶").navigationBarTitleDisplayMode(.inline)
                    .toolbar { Button("完成") { pins = false } }
                }
                .privacyShield()
            }
            .sheet(isPresented: $showingInfo) {
                NavigationStack {
                    List {
                        if let visit = model.visit {
                            Section("当前通话") {
                                LabeledContent("频道人数", value: "\(visit.count) 人")
                                LabeledContent("进入时间") { Text(visit.entered, format: .dateTime.hour().minute().second()) }
                                LabeledContent("已在频道") { Text(visit.entered, style: .timer).monospacedDigit() }
                            }
                        }
                        if let profile = model.timeline?.channel.profile {
                            LabeledContent("频道模式", value: profile.voiceOnly ? "纯语音" : "语音与消息")
                            if !profile.announcement.isEmpty {
                                Section("公告") { Glyphs.label(profile.announcement) }
                            }
                            if !profile.description.isEmpty {
                                Section("介绍") { Glyphs.label(profile.description) }
                            }
                        }
                    }
                    .navigationTitle(model.room?.name ?? "频道信息").navigationBarTitleDisplayMode(.inline)
                    .toolbar { Button("完成") { showingInfo = false } }
                }
                .presentationDetents([.medium, .large])
                .privacyShield()
            }
            .onChange(of: model.room?.current) { _, id in
                pins = false
                showingInfo = false
                if id == nil { switching = false; members = false }
            }
            .onChange(of: model.timeline?.pins.isEmpty) { _, empty in
                if empty != false { pins = false }
            }
        }
    }
}

private struct Disconnected: View {
    @Environment(Model.self) private var model
    var body: some View {
        VStack(spacing: 18) {
            Bird(size: 145)
            if model.phase == "offline" {
                Text("你好，\(model.account?.nickname ?? "")").font(.title2.bold())
                    .lineLimit(2).multilineTextAlignment(.center)
                Text(model.host).foregroundStyle(.secondary)
                Button("加入语音", systemImage: "headphones") { model.join() }
                    .buttonStyle(.glassProminent).controlSize(.large).padding(.top)
            } else {
                ProgressView(model.status)
                Button("取消连接") { model.leave() }
            }
        }
        .padding(26)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(LinearGradient(colors: [.softIris, .clear], startPoint: .top, endPoint: .bottom))
    }
}

private struct CallBanner: View {
    @Environment(Model.self) private var model
    @Environment(\.dynamicTypeSize) private var size
    let visit: ChannelVisit
    let room: Room
    let openInfo: () -> Void

    var body: some View {
        Button(action: openInfo) {
            HStack(spacing: 10) {
                if !size.isAccessibilitySize {
                    HStack(spacing: -10) {
                        ForEach(room.participants.prefix(2)) { member in
                            Avatar(name: member.display, talking: model.talking.contains(member.id), size: 34, asset: member.avatarAssetId)
                                .background(.background, in: .circle)
                        }
                    }
                    .accessibilityHidden(true)
                }
                VStack(alignment: .leading, spacing: 3) {
                    Text(visit.name).font(.headline).lineLimit(1)
                    Text("\(visit.count) 人 · \(visit.entered, style: .time) 加入")
                        .font(.caption).monospacedDigit().foregroundStyle(.secondary)
                    if let text = model.timeline?.channel.profile.announcement, !text.isEmpty {
                        Glyphs.label(text).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                    }
                }.frame(maxWidth: .infinity, alignment: .leading)
                VStack(alignment: .trailing, spacing: 3) {
                    Label(room.udp ? "UDP" : "TCP", systemImage: "waveform")
                        .font(.caption.bold()).foregroundStyle(room.udp ? Color.leaf : .orange)
                    Text(visit.entered, style: .timer)
                        .monospacedDigit().font(.caption.weight(.medium))
                        .foregroundStyle(.secondary)
                        .accessibilityLabel("通话时长")
                }.fixedSize()
                Image(systemName: "chevron.down").foregroundStyle(.secondary).font(.caption2)
            }.padding(.horizontal, 14).padding(.vertical, 11).contentShape(.rect)
        }
        .buttonStyle(.plain)
        .glassEffect(.regular.interactive(), in: .rect(cornerRadius: 24))
        .padding(.horizontal, 12).padding(.vertical, 6)
        .accessibilityHint("查看频道信息和公告")
    }
}

private struct ChannelPicker: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    var body: some View {
        NavigationStack {
            List {
                if let room = model.room {
                    let counts = Dictionary(grouping: room.members, by: \.channel).mapValues(\.count)
                    ForEach(Array(room.navigation.enumerated()), id: \.offset) { _, lane in
                        if let id = lane.id {
                            Button {
                                if id != room.current { model.join(id) }
                                dismiss()
                            } label: {
                                HStack(spacing: 10) {
                                    Group {
                                        if lane.avatar.isEmpty {
                                            Image(systemName: lane.voiceOnly ? "speaker.wave.2" : "bubble.left.and.text.bubble.right")
                                        } else { Glyphs.label(lane.avatar) }
                                    }.frame(width: 27)
                                    Text(lane.name).fontWeight(id == room.current ? .bold : .regular)
                                    Spacer()
                                    if let n = counts[id] {
                                        Label("\(n)", systemImage: "person.fill").font(.caption).foregroundStyle(.secondary)
                                    }
                                    if id == room.current { Image(systemName: "checkmark") }
                                    else if !lane.canEnter { Image(systemName: "lock") }
                                }
                                .padding(.leading, CGFloat(min(lane.depth, 3)) * 10)
                                .frame(minHeight: 35)
                            }
                            .foregroundStyle(id == room.current ? Color.iris : .primary)
                            .disabled(!lane.canEnter)
                        } else {
                            Text(lane.name).font(.subheadline.weight(.semibold)).foregroundStyle(.secondary)
                                .accessibilityAddTraits(.isHeader).listRowBackground(Color.clear)
                        }
                    }
                }
            }
            .navigationTitle("语音频道").navigationBarTitleDisplayMode(.inline)
            .toolbar { Button("完成") { dismiss() } }
        }.presentationDetents([.medium, .large])
    }
}

struct MemberList: View {
    @Environment(Model.self) private var model
    let room: Room

    var body: some View {
        List(room.participants) { peer in
            NavigationLink {
                PeerPage(session: peer.id)
            } label: {
                HStack(spacing: 12) {
                    Avatar(name: peer.display, talking: model.talking.contains(peer.id), asset: peer.avatarAssetId)
                    VStack(alignment: .leading, spacing: 3) {
                        HStack(spacing: 5) {
                            Glyphs.label(peer.display).font(.headline).lineLimit(1)
                            if peer.id == room.session { Text("我").font(.caption).foregroundStyle(.secondary) }
                        }
                        Nameplate(equipment: peer.equipment)
                        if !peer.location.isEmpty {
                            Glyphs.label(peer.location).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                    Spacer()
                    if peer.deafened || peer.selfDeafened { Image(systemName: "speaker.slash.fill").foregroundStyle(.secondary) }
                    if peer.muted || peer.selfMuted || peer.suppressed {
                        Image(systemName: "mic.slash.fill").foregroundStyle(.secondary)
                    } else if model.talking.contains(peer.id) {
                        Image(systemName: "waveform").foregroundStyle(Color.leaf)
                    }
                }.padding(.vertical, 5)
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
                        Avatar(name: member.display, talking: model.talking.contains(session), size: 60, asset: member.avatarAssetId)
                        VStack(alignment: .leading, spacing: 4) {
                            Glyphs.label(member.display).font(.headline)
                            Text("@\(member.username)").font(.callout).foregroundStyle(.secondary)
                            if !member.location.isEmpty { Glyphs.label(member.location).font(.subheadline) }
                        }
                    }
                    if let title = member.equipment?.nameplate {
                        LabeledContent("头衔") { Glyphs.label(title).foregroundStyle(Color.iris) }
                    }
                    if let level = member.level { LabeledContent("等级", value: "\(level)") }
                }
                if let badges = member.equipment?.badges, !badges.isEmpty {
                    Section("徽章") {
                        ForEach(badges) { badge in
                            if let text = badge.text {
                                Label { Glyphs.label(text) } icon: {
                                    Image(systemName: "rosette").foregroundStyle(Color.leaf)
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

private struct VoiceBar: View {
    @Environment(Model.self) private var model
    @GestureState private var held = false
    var body: some View {
        VStack(spacing: 4) {
            if model.interrupted {
                Button("恢复通话音频", systemImage: "speaker.wave.2") { model.restoreAudio(manual: true) }
                    .font(.subheadline.weight(.medium)).frame(minHeight: 44)
            } else if model.microphone.denied {
                Button("前往设置允许使用麦克风", systemImage: "gear") { model.microphone.settings() }
                    .font(.subheadline.weight(.medium)).frame(minHeight: 44)
            } else if model.sound.inputError || model.sound.outputError {
                Button(model.sound.inputError ? "重试麦克风" : "重试播放", systemImage: "arrow.clockwise") {
                    model.restoreAudio(manual: true)
                }.font(.subheadline.weight(.medium)).frame(minHeight: 44)
            }
            HStack(spacing: 10) {
                Button(model.audio.muted ? "打开麦克风" : "关闭麦克风",
                       systemImage: model.audio.muted ? "mic.slash.fill" : "mic.fill") {
                    model.setMuted(!model.audio.muted)
                }.tint(model.audio.muted ? Color.secondary : .leaf)
                    .disabled(model.interrupted || model.microphone.pending)
                Button(model.outputMuted ? "打开声音" : "关闭声音",
                       systemImage: model.outputMuted ? "speaker.slash.fill" : "speaker.wave.2.fill") {
                    model.toggleOutput()
                }.tint(model.outputMuted ? Color.secondary : .iris)
                if model.audio.pushToTalk {
                    Text(model.pressing ? "松开结束" : "按住说话")
                        .foregroundStyle(model.audio.muted ? Color.secondary : .white)
                        .font(.subheadline.bold())
                        .frame(maxWidth: .infinity, minHeight: 45)
                        .background(model.audio.muted ? Color.softIris : (model.pressing ? .leaf : .iris), in: .capsule)
                        .contentShape(.capsule)
                        .gesture(DragGesture(minimumDistance: 0).updating($held) { _, value, _ in value = true })
                        .onChange(of: held) { _, down in if down { model.press() } else { model.release() } }
                        .onDisappear { model.release() }
                        .accessibilityAddTraits(.isButton)
                        .accessibilityHint(model.audio.muted ? "先打开麦克风" : "双击并按住说话")
                } else {
                    Spacer()
                    Text(model.audio.muted ? "已闭麦" : model.sound.speaking ? "正在说话" : "自由说话")
                        .font(.caption.weight(.medium)).foregroundStyle(model.sound.speaking ? Color.leaf : .secondary)
                    Spacer()
                }
                Button("离开语音", systemImage: "phone.down.fill", role: .destructive) { model.leave() }
                    .buttonStyle(.glassProminent).tint(.red)
            }
            .controlSize(.large).labelStyle(.iconOnly).buttonStyle(.glass)
        }
        .padding(.horizontal).padding(.vertical, 8)
        .background(.bar)
    }
}
