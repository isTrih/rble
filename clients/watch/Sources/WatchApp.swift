import SwiftUI
import WatchKit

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
            .emojiText()
            .sheet(isPresented: Binding(get: { store.call.showingControls && store.call.room != nil },
                                        set: { store.call.showingControls = $0 })) {
                if let room = store.call.room {
                    CallPanel(room: room).environment(store)
                }
            }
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
            .confirmationDialog("切换到手表语音？", isPresented: Binding(get: { store.handoff != nil },
                set: { if !$0 { store.handoff = nil } }), titleVisibility: .visible, presenting: store.handoff) { room in
                Button("切换到手表") { Task { await store.join(room, takeover: true) } }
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
    @State private var selectedMember: WatchMember?
    @State private var direct: Room?
    let profile: WatchProfile

    var body: some View {
        NavigationStack {
            List {
                Button {
                    Task { await store.toggleAway() }
                } label: {
                    Label(profile.away == true ? "我回来了" : "暂离", systemImage: profile.away == true ? "checkmark.circle.fill" : "moon.fill")
                }.tint(profile.away == true ? .green : .orange).disabled(store.changingStatus)
                if let room = store.call.room {
                    Button { store.call.showingControls = true } label: {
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
                    ForEach(Array(rooms.enumerated()), id: \.element.instance) { index, room in
                        let preview = directory.preview(room)
                        let section = directory.section(room)
                        if index == 0 || section != directory.section(rooms[index - 1]) {
                            Text(section).font(.caption.bold()).foregroundStyle(.secondary).accessibilityAddTraits(.isHeader)
                        }
                        NavigationLink { Conversation(room: room) } label: {
                            HStack(spacing: 7) {
                                ZStack {
                                    Circle().fill(.indigo.opacity(0.32))
                                    if room.mode == "direct" {
                                        WatchAvatar(name: room.title, face: preview?.portrait?.key,
                                                    frame: preview?.portrait?.equipment?.frame, side: 30, away: preview?.peerAway == true)
                                            .contentShape(Circle())
                                            .highPriorityGesture(TapGesture().onEnded {
                                                if let id = preview?.peerId { selectedMember = WatchMember(id: id) }
                                            })
                                    } else if room.avatar.isEmpty { Image(systemName: room.symbol).foregroundStyle(.white) }
                                    else { Text(room.avatar) }
                                    if room.mode != "direct", let id = room.iconUploadId, id > 0 {
                                        WatchChannelIcon(id: id).id(id)
                                    }
                                }.frame(width: 30, height: 30)
                                VStack(alignment: .leading, spacing: 2) {
                                    Glyphs.label(room.title).font(.headline).lineLimit(1)
                                    if let preview {
                                        HStack(spacing: 4) {
                                            if preview.peerAway == true { Text("暂离").fontWeight(.bold).foregroundStyle(.yellow) }
                                            if !preview.members.isEmpty {
                                                let count = preview.members.count
                                                let limit = WKInterfaceDevice.current().screenBounds.width >= 190 ? 3 : 2
                                                HStack(spacing: -5) {
                                                    ForEach(preview.members.prefix(limit)) { member in
                                                        WatchAvatar(name: member.nickname, face: member.portrait?.key, frame: nil, side: 17)
                                                            .overlay(Circle().stroke(.black, lineWidth: 1))
                                                    }
                                                    if count > limit {
                                                        Text("+\(count - limit)").font(.system(size: 10, weight: .semibold))
                                                            .padding(.horizontal, 4).frame(minHeight: 17)
                                                            .background(.gray, in: .capsule)
                                                    }
                                                }.fixedSize().accessibilityLabel("语音中 \(count) 人")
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
            .sheet(item: $selectedMember) { member in WatchMemberSheet(member: member) { direct = $0 } }
            .navigationDestination(item: $direct) { Conversation(room: $0) }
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
        if preview.latest.hasPrefix("【网易UU远程】") { return "[网易 UU 远程协助]" }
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

private struct CallPanel: View {
    @Environment(WatchStore.self) private var store
    let room: Room
    @State private var diagnostics: String?

    var body: some View {
        let call = store.call
        ScrollView {
            VStack(spacing: 7) {
                Glyphs.label(room.title).font(.headline).lineLimit(2).multilineTextAlignment(.center)
                HStack(spacing: 6) {
                    if let started = call.started {
                        Image(systemName: "waveform").foregroundStyle(.mint)
                        Text("\(call.people) 人")
                        Text(started, style: .timer).monospacedDigit().fixedSize()
                    } else {
                        ProgressView().controlSize(.mini)
                        Text(call.transport)
                    }
                }.font(.caption)
                HStack(spacing: 7) {
                    Button { call.setMuted(!call.muted) } label: {
                        Image(systemName: call.muted || call.blocked || call.deaf ? "mic.slash.fill" : "mic.fill")
                            .frame(maxWidth: .infinity, minHeight: 42)
                    }.disabled(call.blocked || call.deaf || !call.recordingAllowed || call.started == nil)
                        .tint(call.muted ? .gray : .mint)
                        .accessibilityLabel(call.muted ? "打开麦克风" : "闭麦")
                    Button { call.toggleOutput() } label: {
                        Image(systemName: call.deaf ? "speaker.slash.fill" : "speaker.wave.2.fill")
                            .frame(maxWidth: .infinity, minHeight: 42)
                    }.tint(call.deaf ? .gray : .mint)
                        .accessibilityLabel(call.deaf ? "恢复收听" : "关闭声音")
                    Button(role: .destructive) { call.leave() } label: {
                        Image(systemName: "rectangle.portrait.and.arrow.right").frame(maxWidth: .infinity, minHeight: 42)
                    }.tint(.red).accessibilityLabel("离开语音")
                }.buttonBorderShape(.circle).buttonStyle(.borderedProminent)
                if call.blocked { Text("管理员已禁麦").font(.caption2).foregroundStyle(.orange) }
                if !call.recordingAllowed { Text("麦克风未授权 · 仅收听").font(.caption2) }
                if call.started != nil {
                    Button {
                        if let info = call.playback {
                            diagnostics = "输出 \(info.frames) 帧 · 缺帧 \(info.shortages) 次"
                        }
                    } label: {
                        Label(call.transport, systemImage: "antenna.radiowaves.left.and.right")
                    }.font(.caption2).buttonStyle(.plain).foregroundStyle(.secondary).accessibilityLabel("查看语音诊断")
                }
                if let diagnostics { Text(diagnostics).font(.caption2).foregroundStyle(.secondary) }
            }
        }
    }
}

private struct VoiceControls: View {
    @Environment(WatchStore.self) private var store
    let room: Room
    var body: some View {
        let voice = store.call
        if voice.room?.instance == room.instance {
            Button { voice.showingControls = true } label: {
                Label(voice.started == nil ? voice.transport : "语音控制 · \(voice.people) 人",
                      systemImage: voice.muted ? "mic.slash.fill" : "waveform")
            }.tint(.mint)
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

// Keep the row's frame independent of both the network and the current page.
// A watch in a call only displays thumbnails already held by this account.
private struct WatchPhoto: View {
    @Environment(WatchStore.self) private var store
    @Environment(\.scenePhase) private var phase
    let id: Int64
    var fill = false
    private struct Request: Equatable { let id: Int64; let cachedOnly: Bool; let active: Bool }
    @State private var loaded: (Int64, CGImage)?

    var body: some View {
        RoundedRectangle(cornerRadius: 9).fill(Color.gray.opacity(0.22))
            .overlay {
                if let (key, image) = loaded, key == id {
                    Image(decorative: image, scale: 2).resizable().aspectRatio(contentMode: fill ? .fill : .fit)
                } else {
                    Image(systemName: "photo").foregroundStyle(.secondary)
                }
            }
            .clipShape(.rect(cornerRadius: 9))
            .task(id: Request(id: id, cachedOnly: store.loading || store.call.room != nil, active: phase == .active),
                  priority: .background) {
                guard phase == .active, loaded?.0 != id else { return }
                loaded = nil
                if let image = await store.preview(.photo(id)), !Task.isCancelled { loaded = (id, image) }
            }
    }
}

private struct WatchAlbum: View {
    let ids: [Int64]
    let aspect: CGFloat
    @State private var index = 0
    @State private var showing = false

    private func open(_ page: Int) { index = page; showing = true }
    private func turn(_ by: Int) { index = (index + ids.count + by) % ids.count }

    private var controls: some View {
        HStack(spacing: 0) {
            Button { turn(-1) } label: {
                Image(systemName: "chevron.left").frame(width: 36, height: 34).contentShape(.rect)
            }.accessibilityLabel("上一张")
            Text("\(index + 1)/\(ids.count)").monospacedDigit().minimumScaleFactor(0.7).lineLimit(1)
            Button { turn(1) } label: {
                Image(systemName: "chevron.right").frame(width: 36, height: 34).contentShape(.rect)
            }.accessibilityLabel("下一张")
        }
        .font(.caption2.weight(.semibold)).foregroundStyle(.white).buttonStyle(.plain)
        .background { Capsule().fill(.black.opacity(0.68)).padding(.vertical, 4) }
    }

    var body: some View {
        Color.clear.aspectRatio(ids.count == 1 ? aspect : ids.count == 2 ? 2.04 : 1.18, contentMode: .fit)
            .frame(maxWidth: 144)
            .overlay {
                if ids.count < 3 {
                    HStack(spacing: 3) {
                        ForEach(ids.indices, id: \.self) { i in
                            Button { open(i) } label: {
                                WatchPhoto(id: ids[i], fill: ids.count == 2)
                            }.accessibilityLabel("查看图片 \(i + 1)").buttonStyle(.plain)
                        }
                    }
                } else {
                    ZStack(alignment: .bottom) {
                        Button { open(index) } label: {
                            ZStack {
                                ForEach([1, -1], id: \.self) { sign in
                                    RoundedRectangle(cornerRadius: 9).fill(.gray.gradient)
                                        .rotationEffect(.degrees(6 * Double(sign)))
                                        .offset(x: 6 * CGFloat(sign), y: -5)
                                }
                                WatchPhoto(id: ids[index], fill: true)
                                    .overlay { RoundedRectangle(cornerRadius: 9).strokeBorder(.white, lineWidth: 1) }
                            }.padding(.horizontal, 12).padding(.top, 12)
                        }.accessibilityLabel("查看第 \(index + 1) 张图片").buttonStyle(.plain)
                        controls
                    }
                }
            }
            .sheet(isPresented: $showing) {
                VStack(spacing: 2) {
                    WatchPhoto(id: ids[index])
                    if ids.count > 1 { controls }
                }.navigationTitle("图片")
            }
    }
}

/// watchOS fetches history with URLSession, so ask the same Rust scanner
/// used by the other clients for byte ranges as each visible message changes.
private struct MessageBody: View {
    @Environment(\.openURL) private var openURL
    let item: WatchMessage
    @State private var rendered = AttributedString()
    @State private var table: TableRoom?
    private func invite(_ message: WatchMessage.Content?) -> URL? {
        guard let message, message.card == nil, message.attachments?.isEmpty != false,
              message.text.hasPrefix("【网易UU远程】") else { return nil }
        var link: URL?
        var raw = message.text
        withUnsafeMutablePointer(to: &link) { context in
            raw.withUTF8 { bytes in
                rble_watch_invite(UInt(bitPattern: context), bytes.baseAddress, bytes.count) { ctx, _, _, address, length in
                    guard let result = UnsafeMutablePointer<URL?>(bitPattern: ctx), let address else { return }
                    result.pointee = URL(string: String(decoding: UnsafeBufferPointer(start: address, count: length), as: UTF8.self),
                                         encodingInvalidCharacters: false)
                }
            }
        }
        return link
    }
    private struct Hit { let start, end: Int; let target: URL }

    private func format(table: inout TableRoom?) -> AttributedString {
        guard let content = item.content, content.card == nil else { return AttributedString(item.summary) }
        var result = AttributedString()
        var remaining = 32
        func append(_ text: String, url: String? = nil, preview: Bool = true) {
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
                let literal = String(decoding: bytes[hit.start..<end], as: UTF8.self)
                if preview, table == nil, literal.contains("?room="),
                   content.text.contains(literal), url == nil || url == literal {
                    table = WatchLobby.resolve(literal)
                }
                var label = AttributedString(literal)
                label.link = hit.target
                label.underlineStyle = .single
                label.foregroundColor = .cyan
                label.font = .body.weight(.semibold)
                result += label
                cursor = end
                remaining -= 1
            }
            result += AttributedString(String(decoding: bytes[cursor...], as: UTF8.self))
        }
        var pendingText = ""
        for run in content.runs ?? [] {
            if run.url == nil && run.code != true && run.mention == nil && run.quote != true {
                pendingText += run.text
            } else {
                append(pendingText)
                pendingText = ""
                if let url = run.url {
                    append(run.text, url: url, preview: run.code != true && run.quote != true && run.mention == nil)
                } else if run.quote == true && run.code != true { append(run.text, preview: false) }
                else { result += AttributedString(run.text) }
            }
        }
        append(content.runs?.isEmpty != false ? item.summary : pendingText, preview: content.runs?.isEmpty == false)
        if let table, let original = WatchLobby.resolve(item.summary.trimmingCharacters(in: .whitespacesAndNewlines)),
           original.code == table.code { return AttributedString() }
        return result
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            if let url = invite(item.content) {
                Label("网易 UU 远程", systemImage: "desktopcomputer").font(.caption.bold())
                Button("发起远程协助") { openURL(url) }.tint(.teal).font(.caption)
            } else if !rendered.characters.isEmpty {
                Text(rendered)
                    .environment(\.openURL, OpenURLAction { url in
                        guard rendered.runs.contains(where: { $0.link == url }) else { return .discarded }
                        openURL(url)
                        return .handled
                    })
            }
            if let table {
                TableCard(code: table.code, invitation: table.target.absoluteString).id(table.code)
            }
            if let content = item.content, let first = content.photos.first {
                let photos = content.photos
                let aspect = content.imageSizes?.first { $0.uploadId == first }?.aspect ?? 1.5
                WatchAlbum(ids: photos, aspect: aspect).id(photos)
                if photos.count < (content.attachments?.count ?? 0) {
                    Text("其他附件 · 请在手机上查看").font(.caption2)
                }
            }
        }
        .onChange(of: item.content, initial: true) {
            var room: TableRoom?
            rendered = invite(item.content) == nil ? format(table: &room) : AttributedString()
            table = room
        }
    }
}

private struct MuteParticipant: View {
    @Environment(WatchStore.self) private var store
    let room: Room
    let member: RoomPreview.Member
    @State private var applying = false

    var body: some View {
        let muted = member.managedMute == true
        Button {
            guard !applying else { return }
            applying = true
            Task {
                await store.moderate(member, room: room, list: nil, target: nil)
                applying = false
            }
        } label: {
            Image(systemName: muted ? "mic.slash.circle.fill" : "mic.circle")
                .foregroundStyle(muted ? Color.red : Color.mint)
                .frame(width: 34, height: 36).contentShape(.rect)
        }.buttonStyle(.plain).disabled(applying)
            .accessibilityLabel(muted ? "解除管理员闭麦" : "管理员闭麦")
    }
}

private struct ParticipantActions: View {
    @Environment(WatchStore.self) private var store
    @Environment(\.dismiss) private var dismiss
    let room: Room
    let member: RoomPreview.Member
    @State private var list: WatchDestinations?
    @State private var pending: String?
    @State private var loading = true
    @State private var saving = false

    var body: some View {
        let channel = list?.destinations.first { $0.instance == pending }
        List {
            Section("移动到语音频道") {
                if loading { ProgressView() }
                else if let list, !list.destinations.isEmpty {
                    ForEach(list.destinations, id: \.instance) { target in
                        Button(target.name) { pending = target.instance }
                    }
                } else { Text("暂无可移入的频道").font(.caption2) }
            }
        }
        .navigationTitle(member.nickname).disabled(saving)
        .task {
            list = await store.destinations(member, room: room)
            loading = false
        }
        .confirmationDialog(member.nickname, isPresented: Binding(get: { pending != nil },
            set: { if !$0 { pending = nil } }), titleVisibility: .visible, presenting: pending) { action in
            Button("移入「\(channel?.name ?? "")」") {
                saving = true
                Task {
                    await store.moderate(member, room: room, list: list, target: action)
                    dismiss()
                }
            }
        }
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
    @State private var pending: (text: String, reply: Int64?, nonce: String)?
    @State private var reply: (id: Int64, name: String, prefix: String, token: String, inserted: Bool)?
    @State private var serial = 0
    @State private var latestVisible = false
    @State private var showMembers = false
    @State private var direct: Room?
    @State private var selectedMember: WatchMember?

    private func open(_ id: Int64) {
        guard id > 0, store.profile?.id != id else { return }
        selectedMember = WatchMember(id: id)
    }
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

    private func cancelReply() {
        if let reply, reply.inserted, draft.hasPrefix(reply.prefix) {
            draft.removeFirst(reply.prefix.count)
        }
        reply = nil
    }

    private func quote(_ item: WatchMessage) {
        guard canSpeak, !sending else { return }
        cancelReply()
        let mention = room.mode != "direct" && item.author > 0 && item.author != store.profile?.id
        let prefix = mention ? "@\(item.nickname) " : ""
        let token = mention ? "@{member:\(item.author)} " : ""
        let inserted = mention && !draft.hasPrefix(prefix)
        reply = (item.id, item.nickname, prefix, token, inserted)
        if inserted { draft = prefix + draft }
        scroll += 1
    }

    private func send(_ text: String) async {
        guard !sending, canSpeak, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        sending = true
        defer { sending = false }
        var body = text
        if let reply, !reply.prefix.isEmpty, text.hasPrefix(reply.prefix) {
            body = reply.token + String(text.dropFirst(reply.prefix.count))
        }
        let target = reply?.id
        let nonce = pending.flatMap { $0.text == body && $0.reply == target ? $0.nonce : nil } ?? UUID().uuidString
        pending = (body, target, nonce)
        do {
            try await store.send(room, topic: topic?.id, text: body, nonce: nonce, reply: target)
            pending = nil
            reply = nil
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
                        if preview.members.count > 2 {
                            Button {
                                showMembers.toggle()
                            } label: {
                                Label("语音成员 · \(preview.members.count) 人",
                                      systemImage: showMembers ? "chevron.up" : "chevron.down")
                            }.font(.caption)
                        }
                        ForEach(preview.members.prefix(showMembers ? preview.members.count : 2)) { member in
                            HStack {
                                Button { open(member.id) } label: {
                                    WatchAvatar(name: member.nickname, face: member.portrait?.key,
                                                frame: member.portrait?.equipment?.frame, side: 26)
                                        .frame(width: 32, height: 34).contentShape(Rectangle())
                                }.buttonStyle(.plain).disabled(member.id == store.profile?.id)
                                    .accessibilityLabel("查看\(member.nickname)的资料")
                                DeviceMark(member.platform)
                                VStack(alignment: .leading, spacing: 2) {
                                    Glyphs.label(member.nickname).lineLimit(1)
                                    if member.away == true { Text("暂离").font(.caption2.bold()).foregroundStyle(.yellow) }
                                }
                                if member.managedMute != nil, member.id != store.profile?.id {
                                    MuteParticipant(room: room, member: member)
                                    NavigationLink { ParticipantActions(room: room, member: member) } label: {
                                        Image(systemName: "arrow.right.arrow.left").frame(width: 28, height: 36)
                                    }.buttonStyle(.plain).accessibilityLabel("移动到其他频道")
                                }
                            }.font(.caption).foregroundStyle(.mint)
                        }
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
                                Glyphs.label(entry.title).font(.headline)
                                Glyphs.label(entry.summary).font(.caption).lineLimit(2).foregroundStyle(.secondary)
                                Text("\(entry.replies) 条回复").font(.caption2).foregroundStyle(.mint)
                            }
                        }
                    }
                    if !forum {
                        ForEach(rows) { item in
                            let trailing = topic == nil && item.author == store.profile?.id
                            VStack(alignment: trailing ? .trailing : .leading, spacing: 4) {
                                MessageIdentity(item: item, trailing: trailing, open: open)
                                MessageBody(item: item).font(.body)
                                    .multilineTextAlignment(.leading)
                                    .padding(.horizontal, 9).padding(.vertical, 6)
                                    .background(Color.gray.opacity(0.23), in: RoundedRectangle(cornerRadius: 12))
                            }
                            .frame(maxWidth: .infinity, alignment: trailing ? .trailing : .leading)
                            .padding(.vertical, 2)
                            .listRowBackground(Color.clear)
                            .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                                if item.content != nil && canSpeak {
                                    Button("引用", systemImage: "arrowshape.turn.up.left") { quote(item) }.tint(.indigo)
                                }
                            }
                        }
                    }
                    if rows.isEmpty && page.topics.isEmpty { Text(forum ? "还没有话题" : "还没有消息").font(.footnote) }
                }
                if canSpeak {
                    if let reply {
                        HStack {
                            Text("回复 \(reply.name)").font(.caption2).lineLimit(1)
                            Spacer()
                            Button("取消", systemImage: "xmark.circle") { cancelReply() }
                                .labelStyle(.iconOnly).buttonStyle(.plain).disabled(sending)
                        }
                    }
                    TextField(topic == nil ? "发消息" : "回复", text: $draft).emojiText()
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
                        Button {
                            if voiceHere { store.call.showingControls = true }
                            else { proxy.scrollTo("voice", anchor: .top) }
                        } label: {
                            Image(systemName: voiceHere ? "waveform" : "phone").foregroundStyle(.mint)
                        }.accessibilityLabel("语音控制")
                    }
                }
            }
            .navigationDestination(item: $direct) { Conversation(room: $0) }
            .sheet(item: $selectedMember) { member in
                WatchMemberSheet(member: member) { if $0.instance != room.instance { direct = $0 } }
            }
            .navigationTitle(topic?.title ?? room.title)
            .task(id: phase) {
                guard phase == .active else { return }
                while !Task.isCancelled {
                    if canBrowse { await refresh() }
                    do { try await Task.sleep(for: .seconds(6)) } catch { return }
                    await store.refresh(quiet: true)
                    if !canBrowse { serial += 1; history = nil; draft = ""; pending = nil; reply = nil; unread = 0 }
                }
            }
        }
    }
}
