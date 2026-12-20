import SwiftUI

@main
struct RbleWatchApp: App {
    @State private var store = WatchStore()
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            Group {
                if let profile = store.profile {
                    Inbox(profile: profile).id(profile.id)
                } else {
                    SignIn()
                }
            }
            .environment(store)
            .task(id: phase) {
                guard phase == .active else { return }
                await store.restore()
            }
            .onChange(of: store.call.error) { _, failure in
                if let failure { store.call.error = nil; store.report(failure) }
            }
            .alert("Rble", isPresented: Binding(get: { store.notice != nil }, set: { if !$0 { store.notice = nil } })) {
                Button("好") { store.notice = nil }
            } message: { Text(store.notice ?? "") }
            .confirmationDialog("在手表上接听？", isPresented: Binding(get: { store.handoff != nil },
                set: { if !$0 { store.handoff = nil } }), titleVisibility: .visible, presenting: store.handoff) { room in
                Button("接手通话") { Task { await store.join(room, takeover: true) } }
                Button("取消", role: .cancel) { }
            } message: { _ in Text("进入后会结束另一台设备上的语音。") }
        }
    }
}

private struct SignIn: View {
    @Environment(WatchStore.self) private var store
    @State private var name = ""
    @State private var password = ""
    @State private var invite = ""
    @State private var register = false
    @State private var custom = false

    var body: some View {
        @Bindable var store = store
        NavigationStack {
            Form {
                Section {
                    TextField("用户名", text: $name).textContentType(.username).autocorrectionDisabled()
                    SecureField("密码", text: $password).textContentType(register ? .newPassword : .password)
                    if register { SecureField("邀请码", text: $invite) }
                    Button(register ? "注册并登录" : "登录") {
                        Task {
                            await store.login(name, password, register ? invite : "")
                            password = ""
                            invite = ""
                        }
                    }.disabled(store.loading || name.isEmpty || password.isEmpty || (register && invite.isEmpty))
                        .tint(.indigo)
                    if store.loading { ProgressView().accessibilityLabel("正在登录") }
                }
                Button(register ? "已有账号" : "邀请注册") { register.toggle(); invite = "" }
                Button { custom.toggle() } label: {
                    Label(store.host.isEmpty ? WatchAPI.defaultHost : store.host, systemImage: "network")
                        .font(.footnote).lineLimit(1).minimumScaleFactor(0.7)
                }
                if custom {
                    TextField("服务器域名或 IP", text: $store.host).autocorrectionDisabled()
                    Button("默认服务器") { store.host = WatchAPI.defaultHost }
                }
            }
            .disabled(store.loading)
            .navigationTitle("Rble")
        }
    }
}

private struct Inbox: View {
    @Environment(WatchStore.self) private var store
    @Environment(\.scenePhase) private var phase
    @State private var filter = ""
    @State private var unreadOnly = false
    @State private var confirm = false
    let profile: WatchProfile

    var body: some View {
        NavigationStack {
            List {
                if let room = store.call.room {
                    NavigationLink { Conversation(room: room) } label: {
                        Label(room.title, systemImage: "waveform.circle.fill").foregroundStyle(.mint)
                    }
                }
                if let directory = store.directory {
                    let entries = directory.entries
                    let rooms = entries.filter { room in
                        let preview = directory.preview(room)
                        if unreadOnly && (preview?.mentions ?? 0) == 0 && (preview?.unread ?? 0) == 0 { return false }
                        return filter.isEmpty || room.title.localizedCaseInsensitiveContains(filter)
                            || preview?.latest.localizedCaseInsensitiveContains(filter) == true
                            || preview?.members.contains { $0.nickname.localizedCaseInsensitiveContains(filter) } == true
                    }
                    if entries.count > 5 || !filter.isEmpty { TextField("查找会话", text: $filter).autocorrectionDisabled() }
                    if rooms.isEmpty { Text(!filter.isEmpty ? "没有匹配的会话" : unreadOnly ? "没有未读消息" : "暂无可见频道").font(.footnote) }
                    ForEach(rooms, id: \.instance) { room in
                        let preview = directory.preview(room)
                        NavigationLink { Conversation(room: room) } label: {
                            HStack(spacing: 7) {
                                ZStack {
                                    Circle().fill(.indigo.opacity(0.32))
                                    if room.avatar.isEmpty { Image(systemName: room.symbol).foregroundStyle(.white) }
                                    else { Text(room.avatar) }
                                }.frame(width: 30, height: 30)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(room.title).font(.headline).lineLimit(1)
                                    if let preview {
                                        HStack(spacing: 4) {
                                            if !preview.members.isEmpty {
                                                Label("\(preview.members.count)", systemImage: "waveform").foregroundStyle(.mint)
                                            }
                                            Text(excerpt(room, preview))
                                                .lineLimit(1).foregroundStyle(.secondary)
                                        }.font(.caption2)
                                    }
                                }
                                Spacer(minLength: 0)
                                if let preview, preview.mentions > 0 || preview.unread > 0 {
                                    Text(preview.mentions > 0 ? "@" : preview.unread >= 100 ? "99+" : String(preview.unread))
                                        .font(.caption2.bold()).padding(.horizontal, 5).frame(minHeight: 19)
                                        .background(.indigo, in: Capsule())
                                }
                            }
                        }
                    }
                } else { ProgressView().accessibilityLabel("正在加载会话") }
                Button { Task { await store.refresh(quiet: false) } } label: { Label("刷新", systemImage: "arrow.clockwise") }
                Section(profile.nickname) {
                    Button("退出登录", role: .destructive) { confirm = true }
                }
            }
            .navigationTitle(unreadOnly ? "未读" : "会话")
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button(unreadOnly ? "显示全部" : "仅看未读", systemImage: unreadOnly ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease.circle") {
                        unreadOnly.toggle()
                    }
                }
            }
            .confirmationDialog("退出此手表？", isPresented: $confirm, titleVisibility: .visible) {
                Button("退出登录", role: .destructive) { store.logout() }
                Button("取消", role: .cancel) { }
            }
            .task(id: phase) {
                guard phase == .active else { return }
                while !Task.isCancelled {
                    await store.refresh(quiet: store.directory != nil)
                    do { try await Task.sleep(for: .seconds(15)) } catch { return }
                }
            }
        }
    }
    private func excerpt(_ room: Room, _ preview: RoomPreview) -> String {
        if !preview.canBrowse { return "仅限频道内成员" }
        if preview.latest.isEmpty {
            if !preview.announcement.isEmpty { return preview.announcement }
            return room.mode == "voice_only" ? "纯语音" : room.isForum ? "话题" : "暂无消息"
        }
        if room.mode != "direct", let author = preview.latestBy, !author.isEmpty {
            return "\(author) · \(preview.latest)"
        }
        return preview.latest
    }
}

private struct VoiceControls: View {
    @Environment(WatchStore.self) private var store
    let room: Room
    var body: some View {
        let voice = store.call
        if voice.room?.instance == room.instance {
            VStack(spacing: 8) {
                HStack {
                    Text("\(voice.people) 人")
                    if let started = voice.started { Text(started, style: .timer).monospacedDigit() }
                    Text(voice.transport).foregroundStyle(.mint)
                }.font(.caption2)
                if voice.blocked { Text("管理员已禁麦").font(.caption2).foregroundStyle(.orange) }
                if !voice.recordingAllowed { Text("麦克风未授权 · 仅收听").font(.caption2) }
                HStack(spacing: 6) {
                    Button { voice.setMuted(!voice.muted) } label: {
                        Image(systemName: voice.muted || voice.blocked || voice.deaf ? "mic.slash.fill" : "mic.fill")
                    }.disabled(voice.blocked || voice.deaf || !voice.recordingAllowed || voice.started == nil)
                        .accessibilityLabel(voice.muted ? "打开麦克风" : "闭麦")
                    Button { voice.toggleOutput() } label: {
                        Image(systemName: voice.deaf ? "speaker.slash.fill" : "speaker.wave.2.fill")
                    }.accessibilityLabel(voice.deaf ? "恢复收听" : "关闭声音")
                    Button(role: .destructive) { voice.leave() } label: {
                        Image(systemName: "phone.down.fill")
                    }.accessibilityLabel("离开语音").tint(.red)
                }
            }.padding(.vertical, 4)
        } else if let current = voice.room {
            NavigationLink { Conversation(room: current) } label: {
                Label(current.title, systemImage: "waveform").foregroundStyle(.mint)
            }
        } else if store.directory?.preview(room)?.canJoin == true {
            Button { Task { await store.join(room) } } label: {
                Label("加入语音", systemImage: "phone.fill")
            }.disabled(store.loading).tint(.mint)
        }
    }
}

/// watchOS fetches history with URLSession, so ask the same Rust scanner
/// used by the other clients for byte ranges as each visible message changes.
private struct MessageBody: View {
    @Environment(\.openURL) private var openURL
    let item: WatchMessage
    @State private var rendered = AttributedString()
    @State private var pending: URL?
    private struct Hit { let start, end: Int; let target: URL }

    private func format() -> AttributedString {
        guard let content = item.content, content.card == nil else { return AttributedString(item.summary) }
        var result = AttributedString()
        var remaining = 32
        func append(_ text: String, url: String? = nil) {
            guard !text.isEmpty else { return }
            guard remaining > 0, url != nil || text.contains("://") else {
                result += AttributedString(text)
                return
            }
            var hits = [Hit]()
            var raw = url ?? text
            withUnsafeMutablePointer(to: &hits) { context in
                raw.withUTF8 { bytes in
                    rble_watch_links(UInt(bitPattern: context), bytes.baseAddress, bytes.count, url != nil) {
                        ctx, start, end, target, length in
                        guard let list = UnsafeMutablePointer<[Hit]>(bitPattern: ctx), let target,
                              let link = URL(string: String(decoding: UnsafeBufferPointer(start: target, count: length), as: UTF8.self),
                                             encodingInvalidCharacters: false) else { return }
                        list.pointee.append(Hit(start: start, end: end, target: link))
                    }
                }
            }
            let bytes = Array(text.utf8)
            var cursor = 0
            for hit in hits.prefix(remaining) {
                let end = url == nil ? hit.end : bytes.count
                result += AttributedString(String(decoding: bytes[cursor..<hit.start], as: UTF8.self))
                var label = AttributedString(String(decoding: bytes[hit.start..<end], as: UTF8.self))
                label.link = hit.target
                label.underlineStyle = .single
                result += label
                cursor = end
                remaining -= 1
            }
            result += AttributedString(String(decoding: bytes[cursor...], as: UTF8.self))
        }
        var pendingText = ""
        for run in content.runs ?? [] {
            if run.url == nil && run.code != true && run.mention == nil {
                pendingText += run.text
            } else {
                append(pendingText)
                pendingText = ""
                if let url = run.url { append(run.text, url: url) }
                else { result += AttributedString(run.text) }
            }
        }
        append(content.runs?.isEmpty != false ? item.summary : pendingText)
        return result
    }

    var body: some View {
        Text(rendered)
            .onChange(of: item.content, initial: true) { rendered = format() }
            .environment(\.openURL, OpenURLAction { url in
                guard rendered.runs.contains(where: { $0.link == url }) else { return .discarded }
                pending = url
                return .handled
            })
            .confirmationDialog("打开此链接？", isPresented: Binding(get: { pending != nil },
                set: { if !$0 { pending = nil } }), titleVisibility: .visible, presenting: pending) { url in
                Button("打开") { openURL(url) }
                Button("取消", role: .cancel) {}
            } message: { url in Text(verbatim: url.absoluteString) }
    }
}

private struct Conversation: View {
    @Environment(WatchStore.self) private var store
    @Environment(\.scenePhase) private var phase
    let room: Room
    var topic: WatchTopic? = nil
    @State private var history: History?
    @State private var draft = ""
    @State private var sending = false
    @State private var pending: (text: String, nonce: String)?
    @State private var serial = 0
    @State private var latestVisible = false
    @State private var unread = 0
    @State private var readThrough: Int64 = 0
    @State private var scroll = 0

    private var preview: RoomPreview? { store.directory?.preview(room) }
    private var forum: Bool { room.isForum && topic == nil }
    private var canBrowse: Bool { preview?.canBrowse == true && room.mode != "voice_only" }
    private var canSpeak: Bool {
        !forum && canBrowse && history?.access.send == true &&
        history?.topic?.locked != true && history?.topic?.archived != true
    }
    private var rows: [WatchMessage] { history?.rows ?? [] }
    private var voiceHere: Bool { store.call.room?.instance == room.instance }

    private func refresh(follow: Bool = false) async {
        guard canBrowse else { history = nil; return }
        serial += 1
        let expected = serial
        do {
            let page = try await store.history(room, topic: topic?.id)
            guard expected == serial else { return }
            let last = rows.last?.id
            let wasAtEnd = latestVisible
            let first = history == nil
            history = page
            if follow || (first && !room.isForum) || (wasAtEnd && last != page.rows.last?.id) {
                scroll += 1
            } else if let last {
                unread += page.rows.filter { $0.id > last }.count
            }
        } catch {
            guard expected == serial, !Task.isCancelled else { return }
            if let reason = error as? WatchFailure, [.access, .stale, .expired].contains(reason) { history = nil }
            if history == nil || follow { store.report(error) }
        }
    }

    private func send(_ text: String) async {
        guard !sending, canSpeak, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        sending = true
        defer { sending = false }
        let nonce = pending.flatMap { $0.text == text ? $0.nonce : nil } ?? UUID().uuidString
        pending = (text, nonce)
        do {
            try await store.send(room, topic: topic?.id, text: text, nonce: nonce)
            pending = nil
            if draft == text { draft = "" }
            await refresh(follow: true)
        } catch { store.report(error) }
    }

    var body: some View {
        ScrollViewReader { proxy in
            List {
                if room.isVoice || store.call.room != nil {
                    VoiceControls(room: room).id("voice")
                }
                if let preview, topic == nil {
                    if !preview.announcement.isEmpty {
                        Label(preview.announcement, systemImage: "megaphone").font(.caption)
                    }
                    if !preview.members.isEmpty {
                        Text(preview.members.map(\.nickname).joined(separator: "、")).font(.caption).foregroundStyle(.mint)
                    }
                }
                if let page = history, canBrowse {
                    if !page.pins.isEmpty {
                        ForEach(page.pins) { pin in
                            Label { MessageBody(item: pin) } icon: { Image(systemName: "pin.fill") }
                                .font(.caption).lineLimit(3)
                        }
                    }
                    ForEach(page.topics) { entry in
                        NavigationLink { Conversation(room: room, topic: entry) } label: {
                            VStack(alignment: .leading) {
                                Text(entry.title).font(.headline)
                                Text(entry.summary).font(.caption).lineLimit(2).foregroundStyle(.secondary)
                                Text("\(entry.replies) 条回复").font(.caption2).foregroundStyle(.mint)
                            }
                        }
                    }
                    if !forum {
                        ForEach(rows) { item in
                            VStack(alignment: .leading, spacing: 4) {
                                HStack {
                                    Text(item.nickname).fontWeight(.semibold).lineLimit(1)
                                    Spacer()
                                    if let floor = item.floor { Text("\(floor) 楼") }
                                    else { Text(Date(timeIntervalSince1970: TimeInterval(item.createdAt)), style: .time) }
                                }.font(.caption2).foregroundStyle(.secondary)
                                MessageBody(item: item).font(.body)
                            }.padding(.vertical, 2)
                            .listRowBackground(RoundedRectangle(cornerRadius: 14).fill(
                                item.author == store.profile?.id ? Color.indigo.opacity(0.46) : Color.gray.opacity(0.20)))
                        }
                    }
                    if rows.isEmpty && page.topics.isEmpty { Text(forum ? "还没有话题" : "还没有消息").font(.footnote) }
                }
                if canSpeak {
                    TextField(topic == nil ? "发消息" : "回复", text: $draft)
                        .onSubmit { Task { await send(draft) } }.disabled(sending)
                    if !draft.isEmpty {
                        Button("发送") { Task { await send(draft) } }.disabled(sending).tint(.indigo)
                    } else {
                        HStack {
                            ForEach(["收到", "稍等", "👍"], id: \.self) { phrase in
                                Button(phrase) { Task { await send(phrase) } }.font(.caption2).disabled(sending)
                            }
                        }
                    }
                }
                if canBrowse {
                    Button { Task { await refresh() } } label: { Label("刷新", systemImage: "arrow.clockwise") }
                        .id("end")
                        .onAppear { latestVisible = true; unread = 0 }
                        .onDisappear { latestVisible = false }
                        .task(id: phase == .active ? rows.last?.id : nil) {
                            guard let last = rows.last?.id, last > readThrough, !forum, phase == .active else { return }
                            try? await Task.sleep(for: .milliseconds(350))
                            guard latestVisible, !Task.isCancelled else { return }
                            if await store.read(room, topic: topic?.id, through: last) {
                                readThrough = max(last, readThrough)
                            }
                        }
                }
            }
            .onChange(of: scroll) { _, _ in proxy.scrollTo("end", anchor: .bottom) }
            .overlay(alignment: .bottomTrailing) {
                if unread > 0 && !latestVisible {
                    Button { scroll += 1 } label: { Label("\(unread)", systemImage: "arrow.down") }
                        .font(.caption2).fixedSize().tint(.indigo).padding(4)
                }
            }
            .toolbar {
                if room.isVoice {
                    ToolbarItem(placement: .topBarTrailing) {
                        Button { proxy.scrollTo("voice", anchor: .top) } label: {
                            Image(systemName: voiceHere ? "waveform" : "phone").foregroundStyle(.mint)
                        }.accessibilityLabel("语音控制")
                    }
                }
            }
            .navigationTitle(topic?.title ?? room.title)
            .task(id: phase) {
                guard phase == .active else { return }
                while !Task.isCancelled {
                    if canBrowse { await refresh() }
                    do { try await Task.sleep(for: .seconds(6)) } catch { return }
                    await store.refresh(quiet: true)
                    if !canBrowse { serial += 1; history = nil; draft = ""; pending = nil; unread = 0 }
                }
            }
        }
    }
}
