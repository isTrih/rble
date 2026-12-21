import SwiftUI

typealias Fields = [String: Any]

struct Entry: Identifiable {
    let raw: Fields
    var id: Int64 { number(raw["grant_id"] != nil ? "grant_id" : "id") }
    func text(_ field: String) -> String { raw[field] as? String ?? "" }
    func number(_ field: String) -> Int64 { (raw[field] as? NSNumber)?.int64Value ?? Int64(text(field)) ?? 0 }
    func flag(_ field: String) -> Bool { raw[field] as? Bool == true }
    func items(_ field: String) -> [Entry] { (raw[field] as? [Fields] ?? []).map(Entry.init) }
    func object(_ field: String) -> Fields { raw[field] as? Fields ?? [:] }
    func date(_ field: String) -> String {
        guard number(field) != 0 else { return "—" }
        return Date(timeIntervalSince1970: TimeInterval(number(field))).formatted(date: .abbreviated, time: .shortened)
    }
    func json(_ field: String) -> String {
        let data = try? JSONSerialization.data(withJSONObject: object(field), options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes])
        return data.map { String(decoding: $0, as: UTF8.self) } ?? "{}"
    }
    static func parse(_ text: String) -> Fields? {
        (try? JSONSerialization.jsonObject(with: Data(text.utf8))) as? Fields
    }
}

@Observable final class Management {
    private unowned let model: Model
    @ObservationIgnored private var serial: UInt32 = 0
    @ObservationIgnored private var pending: [UInt32: (Fields?) -> Void] = [:]
    private(set) var revision = 0
    private(set) var secret: (title: String, value: String, expiry: String)?
    init(_ model: Model) { self.model = model }

    func reset() {
        close()
        revision &+= 1
    }

    func close() {
        // A late response must never re-open an invitation on the next visit.
        pending.removeAll()
        hideSecrets()
    }
    func hideSecrets() { secret = nil }

    func request(_ action: Fields, done: @escaping (Fields?) -> Void) {
        guard model.account?.manages == true, !model.protected else { done(nil); return }
        serial &+= 1
        let key = serial
        guard model.send("manage", ["request": key, "action": action]) else { done(nil); return }
        pending[key] = done
        Task { [weak self] in
            try? await Task.sleep(for: .seconds(20))
            if let callback = self?.pending.removeValue(forKey: key) {
                callback(nil)
                self?.model.error("响应超时，请刷新确认操作结果。")
            }
        }
    }
    func received(_ key: UInt32, data: Fields?) {
        guard let callback = pending.removeValue(forKey: key) else { return }
        var reply = data
        // Keep issued credentials out of list models and mutation callbacks.
        for (field, title) in [("token", "机器人令牌"), ("code", "邀请码"), ("resetCode", "密码重置码")] {
            if let value = reply?.removeValue(forKey: field) as? String, let data,
               !model.protected, model.account?.manages == true {
                secret = (title, value, Entry(raw: data).date(field == "token" ? "expires_at" : "expiresAt"))
            }
        }
        callback(reply)
    }
}

struct OneTimeValue: View {
    @Environment(Model.self) private var model
    @State private var copied = false
    @State private var revealed = false
    var body: some View {
        NavigationStack {
            if let item = model.admin.secret {
                VStack(spacing: 18) {
                    if revealed {
                        Text(verbatim: item.value).font(.body.monospaced()).privacySensitive()
                    }
                    Button(revealed ? "隐藏" : "显示", systemImage: revealed ? "eye.slash" : "eye") { revealed.toggle() }
                    Text("\(item.expiry) 失效 · 关闭后不再显示").font(.footnote).foregroundStyle(.secondary)
                    Button(copied ? "已复制" : "复制", systemImage: copied ? "checkmark" : "doc.on.doc") {
                        UIPasteboard.general.setItems([["public.utf8-plain-text": item.value]],
                            options: [.localOnly: true, .expirationDate: Date.now.addingTimeInterval(60)])
                        copied = true
                    }.rbleButtonStyle(prominent: true)
                }.padding(24)
                .navigationTitle(item.title).navigationBarTitleDisplayMode(.inline)
                .toolbar { Button("完成") { model.admin.hideSecrets() } }
            }
        }.presentationDetents([.medium])
    }
}

@Observable final class AdminPage {
    let resource: String
    let user: Int64?
    private(set) var rows: [Entry] = []
    private(set) var totals: Entry?
    private(set) var busy = false
    private(set) var failed = false
    private(set) var more = false
    private var request = 0
    var search = ""
    init(_ resource: String, user: Int64? = nil) {
        self.resource = resource
        self.user = user
    }

    func load(_ model: Model, append: Bool = false) {
        request &+= 1
        let generation = request
        var action: Fields = ["kind": "list", "resource": resource, "q": search,
                              "cursor": append ? rows.last?.id ?? 0 : 0]
        if let user { action["user"] = user }
        busy = true
        model.admin.request(action) { [weak self] data in
            guard let self, self.request == generation else { return }
            self.busy = false
            guard let data else { self.failed = true; return }
            self.failed = false
            let key = ["media", "cosmetics", "catalog"].contains(self.resource) ? "items" : self.resource
            let result = Entry(raw: data).items(key)
            self.more = result.count == 50 && self.resource != "roles"
            self.rows = append ? self.rows + result : result
            self.totals = (data["totals"] as? Fields).map(Entry.init)
        }
    }
    func mutate(_ model: Model, _ action: Fields, success: @escaping () -> Void = {}) {
        guard !busy else { return }
        busy = true
        model.admin.request(action) { [self] data in
            busy = false
            guard data != nil else { return }
            if resource == "users" {
                if model.account?.has(1) == true, let id = (action["user"] ?? action["id"]) as? Int64 {
                    refreshMember(id, model)
                }
            } else {
                load(model)
            }
            success()
        }
    }
    private func refreshMember(_ id: Int64, _ model: Model) {
        guard id > 0 else { return }
        model.admin.request(["kind": "list", "resource": "users", "q": String(id), "cursor": id - 1]) { [weak self] fields in
            guard let self, let fields, let index = rows.firstIndex(where: { $0.id == id }),
                  let fresh = Entry(raw: fields).items("users").first(where: { $0.id == id }) else { return }
            rows[index] = fresh
        }
    }
}

struct AdminFooter: View {
    @Environment(Model.self) private var model
    let page: AdminPage
    var body: some View {
        if page.busy {
            ProgressView().frame(maxWidth: .infinity)
        } else if page.failed {
            Button("重新载入", systemImage: "arrow.clockwise") { page.load(model) }
        } else if page.more {
            Button("加载更多") { page.load(model, append: true) }
        } else if page.rows.isEmpty {
            Text("暂无记录").foregroundStyle(.secondary)
        }
    }
}

struct ManagementHome: View {
    @Environment(Model.self) private var model
    var body: some View {
        List {
            if let user = model.account {
                Section {
                    if user.has(1) { NavigationLink { People() } label: { Label("成员管理", systemImage: "person.2") } }
                    if !user.has(1) && (user.has(2) || user.has(4) || user.has(6)) {
                        NavigationLink("按成员 ID 管理") { TargetMember() }
                    }
                    if user.has(3) { NavigationLink { Invitations() } label: { Label("邀请码", systemImage: "ticket") } }
                    if user.has(4) {
                        NavigationLink { RoleList() } label: { Label("角色与权限", systemImage: "person.badge.key") }
                        NavigationLink { OverrideList() } label: { Label("权限覆写", systemImage: "slider.horizontal.3") }
                    }
                }
                Section {
                    if user.canManageChannels {
                        NavigationLink { ChannelAdmin() } label: { Label("频道与论坛", systemImage: "square.stack.3d.up") }
                    }
                    if user.has(6) { NavigationLink { GroupGifts() } label: { Label("按组发放装扮", systemImage: "gift") } }
                    if user.has(5) { NavigationLink { CosmeticsAdmin() } label: { Label("装扮库", systemImage: "sparkles") } }
                    if user.has(14) { NavigationLink { RemoteConfigAdmin() } label: { Label("客户端云控", systemImage: "paintpalette") } }
                    if user.has(15) { NavigationLink { ReleaseAdmin() } label: { Label("版本分发", systemImage: "shippingbox") } }
                    if user.has(16) { NavigationLink { ExtensionsAdmin(plugins: true) } label: { Label("插件", systemImage: "puzzlepiece.extension") } }
                    if user.has(17) { NavigationLink { ExtensionsAdmin(plugins: false) } label: { Label("机器人", systemImage: "cpu") } }
                    if user.has(21) { NavigationLink { StorageAdmin() } label: { Label("媒体存储", systemImage: "externaldrive") } }
                }
                Section {
                    if user.has(22) { NavigationLink { ServerStatus() } label: { Label("运行状态", systemImage: "waveform.path.ecg") } }
                    if user.has(7) { NavigationLink { AuditList() } label: { Label("操作审计", systemImage: "list.clipboard") } }
                }
            }
        }.navigationTitle("管理中心").navigationBarTitleDisplayMode(.inline)
        #if DEBUG && targetEnvironment(simulator)
        .onAppear { DebugChecks.adminVisible = true }
        .onDisappear { DebugChecks.adminVisible = false }
        #endif
    }
}

private struct ServerStatus: View {
    @Environment(Model.self) private var model
    @State private var sample: Entry?
    @State private var busy = false

    private func refresh() {
        guard !busy, model.account?.has(22) == true else { return }
        busy = true
        model.admin.request(["kind": "status"]) { data in
            busy = false
            sample = data.map(Entry.init)
        }
    }

    var body: some View {
        List {
            if let s = sample, model.account?.has(22) == true {
                Section("在线情况") {
                    LabeledContent("语音服务", value: s.flag("voice_online") ? "在线" : "未收到近期心跳")
                    LabeledContent("通话成员", value: s.flag("voice_online") ? String(s.number("voice_members")) : "—")
                    LabeledContent("消息在线", value: String(s.number("messaging_members")))
                    LabeledContent("有效账号", value: String(s.number("members")))
                }
                Section("频道") {
                    LabeledContent("语音频道", value: String(s.number("voice_channels")))
                    LabeledContent("文字论坛", value: String(s.number("forums")))
                    LabeledContent("待处理任务", value: String(s.number("pending_jobs")))
                }
                Section("服务器") {
                    LabeledContent("账号服务", value: s.text("version"))
                    LabeledContent("已运行", value: Duration.seconds(s.number("uptime_seconds")).formatted(.units(allowed: [.days, .hours, .minutes, .seconds], maximumUnitCount: 2)))
                    LabeledContent("媒体存储", value: s.flag("media_configured") ? "已配置" : "未配置")
                    LabeledContent("归属地数据库", value: s.text("region_version").isEmpty ? "—" : s.text("region_version"))
                    LabeledContent("数据结构版本", value: String(s.number("schema")))
                    LabeledContent("采样时间", value: s.date("observed_at"))
                }
            } else if busy { ProgressView() }
            else { Button("重新载入", action: refresh) }
        }
        .navigationTitle("运行状态")
        .toolbar { Button("刷新", systemImage: "arrow.clockwise", action: refresh).disabled(busy) }
        .task { refresh() }
    }
}

private struct TargetMember: View {
    @State private var page = AdminPage("users")
    @State private var target = ""
    var body: some View {
        Form {
            TextField("成员 ID", text: $target).keyboardType(.numberPad)
            if let id = Int64(target), id > 0 {
                NavigationLink("管理成员 #\(id)") {
                    MemberControl(page: page, original: Entry(raw: ["id": id, "nickname": "成员 #\(id)"]))
                }
            }
        }
        .navigationTitle("按成员 ID 管理")
    }
}

private struct People: View {
    @Environment(Model.self) private var model
    @State private var page = AdminPage("users")
    @State private var choosing = false
    @State private var selected = [Int64: Entry]()

    private func toggle(_ row: Entry) {
        if selected.removeValue(forKey: row.id) != nil { return }
        guard selected.count < 100 else { return model.error("一次最多选择 100 人。") }
        selected[row.id] = row
    }

    var body: some View {
        List {
            if choosing {
                NavigationLink("批量管理用户组 · \(selected.count) 人") {
                    BatchMemberships(users: selected.values.sorted { $0.id < $1.id }) {
                        selected.removeAll()
                        choosing = false
                        page.load(model)
                    }
                }.disabled(selected.isEmpty || page.busy)
            }
            ForEach(page.rows) { row in
                if choosing {
                    Button { toggle(row) } label: {
                        Label(row.text("nickname") + " · @" + row.text("username"),
                              systemImage: selected[row.id] == nil ? "circle" : "checkmark.circle.fill")
                    }.disabled(!row.flag("can_assign_roles") || row.id == model.account?.id)
                } else {
                    NavigationLink { MemberControl(page: page, original: row) } label: {
                        HStack {
                            Avatar(name: row.text("nickname"), size: 38)
                            VStack(alignment: .leading, spacing: 3) {
                                Glyphs.label(row.text("nickname")).font(.headline)
                                Text("@\(row.text("username"))  ·  Lv.\(row.number("level"))")
                                    .font(.footnote).foregroundStyle(.secondary)
                            }
                            Spacer()
                            if row.flag("disabled") { Text("停用").foregroundStyle(.red) }
                            else {
                                if row.flag("voice_online") { Image(systemName: "headphones").foregroundStyle(Color.leaf) }
                                if row.flag("ws_online") { Image(systemName: "bubble.left.fill").foregroundStyle(Color.iris) }
                            }
                        }
                    }
                }
            }
            AdminFooter(page: page)
        }
        .navigationTitle("成员管理")
        .toolbar {
            if model.account?.has(4) == true {
                Button(choosing ? "取消" : "多选") {
                    selected.removeAll()
                    choosing.toggle()
                }
            }
        }
        .searchable(text: $page.search, prompt: "账号、昵称或 ID")
        .task(id: page.search) {
            if !page.search.isEmpty { try? await Task.sleep(for: .milliseconds(300)) }
            if !Task.isCancelled { page.load(model) }
        }
        .refreshable { page.load(model) }
    }
}

private struct MemberControl: View {
    @Environment(Model.self) private var model
    let page: AdminPage
    let original: Entry
    @State private var action = ""
    @State private var confirm = false
    @State private var edit = false
    private let titles = ["reset": "重置密码", "signout": "强制下线", "disable": "禁用账号", "enable": "启用账号",
                          "mute": "全服禁麦", "unmute": "解除禁麦"]
    private var isVoiceAction: Bool { action == "mute" || action == "unmute" }
    private var member: Entry { page.rows.first { $0.id == original.id } ?? original }
    private var target: String {
        let name = member.text("username")
        return name.isEmpty ? "成员 #\(member.id)" : "@\(name) · #\(member.id)"
    }
    private func ask(_ op: String) { action = op; confirm = true }

    var body: some View {
        List {
            Section {
                if member.raw["username"] != nil {
                    LabeledContent("账号", value: "@" + member.text("username"))
                }
                LabeledContent("ID", value: String(member.id))
                if !member.text("bio").isEmpty { Text(member.text("bio")) }
                if member.raw["level"] != nil {
                    LabeledContent("等级与经验", value: "Lv.\(member.number("level")) · \(member.number("xp")) XP")
                    LabeledContent("最近登录", value: member.date("lastLoginAt"))
                    LabeledContent("消息", value: member.flag("ws_online") ? "在线" : "离线")
                    LabeledContent("语音", value: member.raw["voice_online"] is NSNull ? "未知" : member.flag("voice_online") ? "在线" : "离线")
                }
                if model.account?.canReadConnections == true || model.account?.id == member.id {
                    NavigationLink("连接记录") { ConnectionHistory(user: member.id) }
                }
            }
            let devices = member.items("devices")
            if !devices.isEmpty {
                Section("登录设备") {
                    ForEach(Array(devices.enumerated()), id: \.offset) { _, device in
                        LabeledContent(device.text("platform") + " · " + device.text("app_version"),
                                       value: "图标库 \(device.number("icon_pack_version"))")
                    }
                }
            }
            if let actor = model.account {
                Section {
                    if actor.has(6) { NavigationLink("发放与回收装扮") { MemberGrants(user: member.id) } }
                    if member.id != actor.id {
                        if actor.has(4) {
                            NavigationLink("分配角色") { RoleAssignment(member: member, users: page) }
                        }
                        if actor.has(2) {
                            Button("等级、经验与扩展资料") { edit = true }
                            if member.flag("can_voice_mute") {
                                if member.flag("voice_online") {
                                    NavigationLink("移动语音频道") { VoiceDestination(member: member, page: page) }
                                }
                                let muted = member.flag("voice_muted")
                                Button(muted ? "解除禁麦" : "全服禁麦", systemImage: muted ? "mic" : "mic.slash") {
                                    ask(muted ? "unmute" : "mute")
                                }
                            }
                            if !member.flag("disabled") {
                                Button("强制下线") { ask("signout") }
                                Button("重置密码", role: .destructive) { ask("reset") }
                                Button("禁用账号", role: .destructive) { ask("disable") }
                            }
                            if member.flag("disabled") || member.raw["disabled"] == nil { Button("启用账号") { ask("enable") } }
                        }
                    }
                }.disabled(page.busy)
            }
        }
        .navigationTitle(member.text("nickname"))
        .navigationDestination(isPresented: $edit) { LevelEditor(member: member, page: page) }
        .confirmationDialog("\(titles[action] ?? "") · \(target)？",
                            isPresented: $confirm, titleVisibility: .visible) {
            Button(titles[action] ?? "确认", role: .destructive) {
                if isVoiceAction {
                    page.mutate(model, ["kind": "voice_mute", "muted": action == "mute", "id": member.id])
                } else {
                    page.mutate(model, ["kind": "account", "action": action, "id": member.id])
                }
            }
        } message: {
            if isVoiceAction { Text("对所有设备生效。保留通话和收听，解除限制不会打开成员主动关闭的麦克风。") }
            else { Text(action == "reset" ? "旧密码和所有登录会话将立即失效。请先核实身份，再将 15 分钟内有效的一次性重置码私下交给本人。" : "该成员的现有会话会失效。") }
        }
    }
}

private struct LevelEditor: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    let member: Entry
    let page: AdminPage
    @State private var level = ""
    @State private var xp = ""
    @State private var metadata = ""

    var body: some View {
        Form {
            TextField("等级", text: $level).keyboardType(.numberPad)
            TextField("经验", text: $xp).keyboardType(.numberPad)
            Section("扩展资料 · JSON") { TextEditor(text: $metadata).font(.body.monospaced()).frame(minHeight: 130) }
        }
        .navigationTitle("成员资料")
        .onAppear {
            if member.raw["level"] != nil {
                level = String(member.number("level")); xp = String(member.number("xp")); metadata = member.json("metadata")
            }
        }
        .toolbar {
            Button("保存") {
                var updates: Fields = [:]
                if !level.isEmpty {
                    guard let rank = Int(level) else { model.error("请检查等级。"); return }
                    updates["level"] = rank
                }
                if !xp.isEmpty {
                    guard let experience = Int64(xp) else { model.error("请检查经验值。"); return }
                    updates["xp"] = experience
                }
                if !metadata.isEmpty {
                    guard let data = Entry.parse(metadata) else { model.error("请检查 JSON 格式。"); return }
                    updates["metadata"] = data
                }
                page.mutate(model, ["kind": "level", "id": member.id, "body": updates]) { dismiss() }
            }.disabled(page.busy || (level.isEmpty && xp.isEmpty && metadata.isEmpty))
        }
    }
}

private struct Invitations: View {
    @Environment(Model.self) private var model
    @State private var page = AdminPage("invites")
    @State private var creating = false
    @State private var label = ""
    @State private var uses = "1"
    @State private var hours = "24"
    @State private var revoking: Entry?

    var body: some View {
        List {
            ForEach(page.rows) { row in
                let expired = row.number("expiresAt") > 0 && Double(row.number("expiresAt")) <= Date.now.timeIntervalSince1970
                let spent = row.number("used") >= row.number("maxUses")
                let state = row.flag("revoked") ? "已撤销" : expired ? "已过期" : spent ? "已用完" : ""
                HStack {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(row.text("label").isEmpty ? "#\(row.id)" : row.text("label")).font(.headline)
                        Text("\(row.number("used")) / \(row.number("maxUses")) 次 · \(row.date("expiresAt"))")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer()
                    if state.isEmpty { Button("撤销", role: .destructive) { revoking = row }.buttonStyle(.borderless) }
                    else { Text(state).font(.footnote).foregroundStyle(.secondary) }
                }
            }
            AdminFooter(page: page)
        }.navigationTitle("邀请码")
        .toolbar { Button("新建邀请", systemImage: "plus") { label = ""; uses = "1"; hours = "24"; creating = true } }
        .task { page.load(model) }.refreshable { page.load(model) }
        .alert("新建邀请", isPresented: $creating) {
            TextField("备注", text: $label)
            TextField("可用次数", text: $uses).keyboardType(.numberPad)
            TextField("有效小时数", text: $hours).keyboardType(.numberPad)
            Button("取消", role: .cancel) {}
            Button("生成") {
                guard let n = Int(uses), let h = Int(hours), (1...1000).contains(n), (1...8760).contains(h) else {
                    model.error("可用 1–1000 次，有效期为 1–8760 小时。"); return
                }
                page.mutate(model, ["kind": "invite", "label": label, "max_uses": n, "hours": h])
            }.disabled(page.busy)
        } message: { Text("依次填写备注、使用次数和有效小时数。") }
        .confirmationDialog("撤销邀请码？", isPresented: Binding(get: { revoking != nil }, set: { if !$0 { revoking = nil } }),
                            titleVisibility: .visible, presenting: revoking) { row in
            Button("立即撤销", role: .destructive) { page.mutate(model, ["kind": "revoke_invite", "id": row.id]) }
        }
    }
}

private struct AuditList: View {
    @Environment(Model.self) private var model
    @State private var page = AdminPage("audit")
    var body: some View {
        List {
            ForEach(page.rows) { row in
                DisclosureGroup {
                    LabeledContent("操作者", value: row.number("actor") == 0 ? "系统" : String(row.number("actor")))
                    LabeledContent("目标", value: String(row.number("target")))
                    LabeledContent("结果", value: row.text("result"))
                    Text(row.text("request_id")).font(.caption.monospaced()).textSelection(.enabled)
                } label: {
                    VStack(alignment: .leading, spacing: 5) {
                        Text(row.text("action")).font(.subheadline.weight(.medium))
                        Text(row.date("at")).font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
            AdminFooter(page: page)
        }.navigationTitle("操作审计")
        .task { page.load(model) }.refreshable { page.load(model) }
    }
}
