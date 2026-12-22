import AVKit
import SwiftUI

// An output-only session has no availableInputs. The system picker can
// still select Bluetooth media outputs even when the microphone is closed.
private struct SystemOutputPicker: UIViewRepresentable {
    func makeUIView(context: Context) -> AVRoutePickerView { AVRoutePickerView() }
    func updateUIView(_ view: AVRoutePickerView, context: Context) {}
}

private struct LocalDiagnostics: View {
    @Environment(Model.self) private var model
    private func perform(_ action: String) {
        model.send("debug", ["action": action])
    }

    var body: some View {
        List {
            Section {
                Toggle("记录运行状态", isOn: Binding(
                    get: { model.debugEnabled }, set: { perform($0 ? "enable" : "disable") }
                ))
            } footer: {
                Text("只在本机保留最近 1 MiB 的连接、音频和操作状态。不保存聊天内容、语音、地址或凭据。")
            }
            Section {
                Button("准备诊断文件", systemImage: "doc.badge.gearshape") {
                    model.debugExport = nil
                    perform("export")
                }
                if let file = model.debugExport {
                    ShareLink(item: file) { Label("保存或分享记录", systemImage: "square.and.arrow.up") }
                }
                Button("清空本机记录", role: .destructive) { perform("clear") }
            }
        }
        .navigationTitle("本机诊断")
        .onAppear { model.debugExport = nil; perform("status") }
    }
}

struct SettingsPage: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    var managing = false
    @State private var confirmLogout = false
    @State private var clearMedia = false
    @State private var about = false
    @AppStorage("hideInSwitcher") private var hideInSwitcher = false
    @AppStorage("followServerIcon") private var followIcon = false

    var body: some View {
        NavigationStack {
            Group {
                if managing { ManagementHome() }
                else { settings }
            }
            .toolbar { Button("完成") { dismiss() } }
        }
        .id(model.admin.revision)
        .sheet(isPresented: Binding(get: { model.admin.secret != nil }, set: { if !$0 { model.admin.hideSecrets() } })) {
            OneTimeValue().withNotices()
        }
        .onDisappear { model.admin.close() }
        .withNotices()
    }

    private var settings: some View {
        List {
            if let user = model.account {
                Section {
                    NavigationLink {
                        EditProfile(nickname: user.nickname, bio: user.bio) { dismiss() }
                    } label: {
                        HStack(spacing: 14) {
                            Avatar(name: user.nickname, size: 54, asset: user.avatarAssetId, equipment: user.equipment)
                            VStack(alignment: .leading, spacing: 4) {
                                Glyphs.label(user.nickname).font(.headline).lineLimit(1)
                                Text("@\(user.username) · Lv.\(user.level) · \(user.xp) XP")
                                    .font(.footnote).foregroundStyle(.secondary)
                            }
                        }.padding(.vertical, 6)
                    }
                    AwayButton()
                    NavigationLink { Wardrobe() } label: { Label("我的装扮", systemImage: "sparkles") }
                }
                Section {
                    NavigationLink { SoundPreferences() } label: { Label("语音设置", systemImage: "waveform") }
                    NavigationLink { LocalDiagnostics() } label: { Label("本机诊断", systemImage: "stethoscope") }
                    Button { clearMedia = true } label: {
                        LabeledContent {
                            if model.files.checkingCache { ProgressView() }
                            else if let bytes = model.files.cacheBytes {
                                Text(ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file))
                            }
                        } label: { Label("媒体缓存", systemImage: "internaldrive") }
                    }
                    .onAppear { model.files.mediaCache() }
                    .disabled(model.files.checkingCache)
                    .confirmationDialog("清理此账号在本机的头像、图片和视频缓存？", isPresented: $clearMedia, titleVisibility: .visible) {
                        Button("清理缓存", role: .destructive) { model.files.mediaCache(clear: true) }
                    }
                    if UIApplication.shared.supportsAlternateIcons {
                        Toggle("图标跟随服务器", isOn: $followIcon)
                    }
                    Toggle("隐藏多任务预览", isOn: $hideInSwitcher)
                    NavigationLink { DevicesPage() } label: { Label("登录设备", systemImage: "desktopcomputer") }
                    NavigationLink { ConnectionHistory(user: user.id) } label: { Label("连接记录", systemImage: "lock.shield") }
                }
                if user.manages {
                    Section {
                        NavigationLink { ManagementHome() } label: { Label("管理中心", systemImage: "shield.lefthalf.filled") }
                    }
                }
                Section {
                    LabeledContent("服务器", value: model.host)
                    LabeledContent("消息连接", value: model.online ? "在线" : "正在恢复")
                    Button("关于 Rble", systemImage: "info.circle") { about = true }
                }
                Button("退出登录", role: .destructive) { confirmLogout = true }
            }
        }
        .navigationTitle("我的设置")
        .sheet(isPresented: $about) { About().withNotices() }
        .confirmationDialog("退出此设备并撤销当前会话？", isPresented: $confirmLogout, titleVisibility: .visible) {
            Button("退出登录", role: .destructive) {
                model.release()
                model.send("logout")
            }
        }
    }
}

private struct EditProfile: View {
    @Environment(Model.self) private var model
    @State var nickname: String
    @State var bio: String
    let saved: () -> Void
    @State private var pending: UInt32?
    var body: some View {
        Form {
            if model.files.canAvatar {
                Section {
                    HStack {
                        Avatar(name: nickname, size: 56, asset: model.account?.avatarAssetId, equipment: model.account?.equipment)
                        if model.files.changingAvatar {
                            ProgressView()
                            Button("取消") { model.files.cancel() }
                        } else { MediaPicker(avatar: true) }
                    }
                    if model.account?.avatarAssetId != nil {
                        Button("恢复默认头像") { model.files.clearAvatar() }.disabled(model.files.busy)
                    }
                }
            }
            if model.files.canAvatar {
                Section("个人封面") {
                    ProfileBanner(id: model.account?.coverAssetId).clipShape(.rect(cornerRadius: 12))
                    MediaPicker(avatar: true, cover: true)
                    if model.account?.coverAssetId != nil {
                        Button("恢复默认封面") { model.files.clearAvatar(cover: true) }.disabled(model.files.busy)
                    }
                }
            }
            Section("昵称") { TextField("昵称", text: $nickname) }
            Section("个人简介") { TextField("介绍一下自己", text: $bio, axis: .vertical).lineLimit(3...8) }
        }
        .navigationTitle("编辑资料").navigationBarTitleDisplayMode(.inline)
        .toolbar {
            Button(pending == nil ? "保存" : "保存中…") {
                let id = UInt32.random(in: 1...UInt32.max)
                if model.send("profile", ["request": id, "nickname": nickname.trimmingCharacters(in: .whitespacesAndNewlines), "bio": bio]) {
                    pending = id
                }
            }
            .disabled(pending != nil || model.files.changingAvatar || nickname.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        }
        .disabled(pending != nil)
        .onChange(of: model.profileResult) { _, result in
            guard let result, pending == result.request else { return }
            pending = nil
            if result.success { saved() }
        }
    }
}

struct SoundPreferences: View {
    @Environment(Model.self) private var model

    private func tuning<Value>(_ key: WritableKeyPath<VoiceTuning, Value>) -> Binding<Value> {
        Binding(get: { model.audio.tuning[keyPath: key] }, set: { value in
            var next = model.audio.tuning
            next[keyPath: key] = value
            if let body = try? model.object(next), model.send("tune", ["tuning": body]) {
                model.audio.tuning = next
            }
        })
    }

    private func preference(_ key: WritableKeyPath<AudioOptions, Bool>) -> Binding<Bool> {
        Binding(get: { model.audio[keyPath: key] }, set: { value in
            model.audio[keyPath: key] = value
            model.configure()
        })
    }
    var body: some View {
        Form {
            Section {
                Picker("发送音质", selection: tuning(\.quality)) {
                    Text("省流 · 32").tag(VoiceTuning.Quality.economy)
                    Text("均衡 · 48").tag(VoiceTuning.Quality.balanced)
                    Text("高清 · 64").tag(VoiceTuning.Quality.high)
                }.pickerStyle(.segmented)
            } header: { Text("发送音质 · kbps") }
            Section("输入") {
                if model.inCall {
                    LabeledContent("麦克风") { OutputMenu(input: true) }
                }
                Toggle("按住说话", isOn: preference(\.pushToTalk))
                Toggle("背景降噪（含电流声）", isOn: preference(\.noiseSuppression))
                Toggle("麦克风低频过滤", isOn: tuning(\.lowCut))
                Toggle("回声消除", isOn: preference(\.echoCancellation))
                Toggle("同频道入场提示音", isOn: preference(\.joinSound))
                if model.microphone.denied {
                    Button("前往设置允许使用麦克风") { model.microphone.settings() }
                }
            }
            Section("输出") {
                Toggle("收听时过滤低频和嗡声", isOn: tuning(\.listenLowCut))
                if model.inCall {
                    LabeledContent("通话设备") { OutputMenu() }
                    if model.audio.muted && !model.interrupted {
                        LabeledContent("系统播放设备") {
                            SystemOutputPicker().frame(width: 44, height: 44)
                                .accessibilityLabel("选择系统播放设备")
                        }
                    }
                }
                if UIDevice.current.userInterfaceIdiom == .phone {
                    Picker("无耳机时首选", selection: Binding(
                        get: { model.defaultSpeaker }, set: { model.defaultSpeaker = $0 }
                    )) {
                        Text("扬声器").tag(true)
                        Text("听筒").tag(false)
                    }
                }
                if model.picture.supported {
                    Toggle("切到后台时使用画中画", isOn: Binding(
                        get: { model.pictureEnabled }, set: { model.pictureEnabled = $0 }
                    ))
                }
                Toggle("锁屏与灵动岛显示通话", isOn: Binding(
                    get: { model.liveEnabled }, set: { model.liveEnabled = $0 }
                ))
            }
            Section {
                LabeledContent("语音连接", value: model.status)
                LabeledContent("本次通话重连", value: "\(model.reconnects) 次")
                if let room = model.room {
                    LabeledContent("音频模式", value: model.audioPath)
                    if model.audioRate > 0 { LabeledContent("设备采样率", value: "\(model.audioRate) Hz") }
                    if let result = model.callbackStatus { LabeledContent("音频回调", value: result) }
                    LabeledContent(room.udp ? "UDP 往返时间" : "TCP 往返时间",
                                   value: model.quality?.delay(udp: room.udp) ?? "测量中")
                    if let quality = model.quality {
                        LabeledContent("UDP 上行丢包", value: quality.loss)
                        LabeledContent("自动回退", value: "\(quality.udpFallbacks) 次")
                        LabeledContent("接收端补帧", value: quality.playback.compensation)
                        LabeledContent("累计回收积压", value: "\(quality.playback.recoveredMs) ms")
                            .accessibilityHint("本次语音连接所有说话人累计缩短的播放缓冲时长")
                        LabeledContent("本机队列丢包", value: "发送 \(quality.localSendDrops) · 接收 \(quality.localReceiveDrops)")
                            .accessibilityHint("仅统计队列已满或等待超时的包，切频道和闭麦时主动清理的音频不计入")
                        let io = quality.playback
                        LabeledContent("有声音的回调", value: "采集 \(io.inputSignal) · 播放 \(io.outputSignal)")
                            .accessibilityHint("通话期间累计。静音与无人说话时不会增加。")
                        LabeledContent("驱动估算采集延迟", value: io.driverDelay(io.inputUs))
                        LabeledContent("驱动估算播放延迟", value: io.driverDelay(io.outputUs))
                        LabeledContent("设备缓冲异常", value: "\(io.driverXruns) 次")
                    }
                    Button("刷新语音数据", systemImage: "arrow.clockwise") { model.checkAudio() }
                    Button("重新接通音频", systemImage: "headphones") { model.restoreAudio(manual: true) }
                        .disabled(model.switchingDevice || model.openingMic)
                }
                Toggle("只使用 TCP", isOn: Binding(
                    get: { model.tunnel },
                    set: { enabled in
                        if model.send("tunnel", ["enabled": enabled]) { model.tunnel = enabled }
                    }
                ))
            } footer: {
                Text("默认优先使用低延迟 UDP。网络受限时会自动切换至 TCP。")
            }
        }
        .navigationTitle("语音设置").navigationBarTitleDisplayMode(.inline)
        .onChange(of: model.room?.udp, initial: true) {
            if model.connected { model.send("diagnostics") }
        }
    }
}

private struct Wardrobe: View {
    @Environment(Model.self) private var model
    var body: some View {
        List {
            if model.inventory.isEmpty {
                ContentUnavailableView("还没有装扮", systemImage: "sparkles")
            } else {
                let selected = model.equipped.compactMap { id in model.inventory.first { $0.id == id } }
                if !selected.isEmpty {
                    Section("佩戴中") {
                        ForEach(selected) { item in
                            HStack {
                                summary(item)
                                Spacer()
                                if item.ordered {
                                    let peers = selected.filter { $0.kind == item.kind }
                                    Button("前移", systemImage: "arrow.up") { model.wear(item, move: -1) }
                                        .disabled(item.id == peers.first?.id)
                                    Button("后移", systemImage: "arrow.down") { model.wear(item, move: 1) }
                                        .disabled(item.id == peers.last?.id)
                                }
                                Button("取下", systemImage: "minus.circle") { model.wear(item) }
                            }.labelStyle(.iconOnly).buttonStyle(.borderless)
                        }
                    }
                }
                Section("装扮库") {
                    ForEach(model.inventory) { item in
                        HStack {
                            summary(item)
                            Spacer()
                            if model.equipped.contains(item.id) {
                                Image(systemName: "checkmark").foregroundStyle(Color.leaf)
                            } else {
                                Button("佩戴") { model.wear(item) }.buttonStyle(.bordered)
                            }
                        }
                    }
                }
            }
        }
        .navigationTitle("我的装扮").navigationBarTitleDisplayMode(.inline)
        .task { model.send("inventory") }
    }

    @ViewBuilder private func summary(_ item: Grant) -> some View {
        if item.kind == "title" { TitlePlate(item: item.title, limit: 88) }
        else { Emblem(key: item.art, size: 36) }
        VStack(alignment: .leading, spacing: 4) {
            Glyphs.label(item.name)
            Text(item.category).font(.caption).foregroundStyle(.secondary)
            if let at = item.expiresAt {
                Text("\(Date(timeIntervalSince1970: Double(at)), style: .date) 到期")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
    }
}

private struct DevicesPage: View {
    @Environment(Model.self) private var model
    @State private var removing: LoginDevice?
    var body: some View {
        List(model.sessions) { device in
            VStack(alignment: .leading, spacing: 5) {
                HStack {
                    Text("\(device.platform) · \(device.appVersion)").font(.headline)
                    Spacer()
                    if device.current { Text("本机").font(.caption).foregroundStyle(Color.leaf) }
                    else { Button("移除", role: .destructive) { removing = device }.buttonStyle(.borderless) }
                }
                Text("图标库 v\(device.iconPackVersion)").font(.caption).foregroundStyle(.secondary)
                Text(Date(timeIntervalSince1970: Double(device.createdAt)), format: .dateTime)
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        .task { model.send("devices") }
        .refreshable { model.send("devices") }
        .navigationTitle("登录设备").navigationBarTitleDisplayMode(.inline)
        .confirmationDialog("移除设备并断开它的会话？", isPresented: Binding(
            get: { removing != nil }, set: { if !$0 { removing = nil } }
        ), titleVisibility: .visible, presenting: removing) { device in
            Button("移除", role: .destructive) { model.send("revoke", ["id": device.id]) }
        }
    }
}

struct ConnectionHistory: View {
    @Environment(Model.self) private var model
    let user: Int64
    @State private var reveal = false
    var body: some View {
        List {
            if model.account?.id == user || model.account?.canReadConnections == true {
                Toggle("显示完整 IP", isOn: $reveal)
                if model.historyTarget == user {
                    ForEach(model.history) { record in
                        VStack(alignment: .leading, spacing: 6) {
                            HStack {
                                Text(record.source == "voice" ? "语音" : "账号")
                                Spacer()
                                Text(reveal ? record.ip : "••••••••").monospacedDigit().privacySensitive()
                            }
                            if let region = record.region { Glyphs.label(region).font(.subheadline) }
                            Text(Date(timeIntervalSince1970: Double(record.at)), format: .dateTime)
                                .font(.caption).foregroundStyle(.secondary)
                        }.padding(.vertical, 3)
                    }
                    if model.moreHistory {
                        Button("加载更早记录") { model.loadHistory(user, append: true) }
                    }
                } else {
                    Button("重新加载") { model.loadHistory(user) }
                }
            }
        }
        .navigationTitle("连接记录").navigationBarTitleDisplayMode(.inline)
        .refreshable { model.loadHistory(user) }
        .task { model.loadHistory(user) }
        .onDisappear { model.clearHistory() }
        .onChange(of: model.protected) { _, protected in if protected { reveal = false } }
    }
}
