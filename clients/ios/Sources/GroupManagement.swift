import SwiftUI

/// Actions are attached only to current, individually authorized occupants.
struct ParticipantActions: View {
    @Environment(Model.self) private var model
    let member: Place.Occupant
    @State private var moving = false
    @State private var applying = false
    @State private var asking = false

    var body: some View {
        if let muted = member.managedMute, member.id != model.account?.id, let source = model.places?.first(where: {
            $0.members.contains(where: { $0.id == member.id && $0.managedMute == muted })
        })?.instance {
            let title = muted ? "解除管理员闭麦" : "管理员闭麦"
            Menu {
                Button(title, systemImage: muted ? "mic" : "mic.slash") { asking = true }
                Button("移动到语音频道", systemImage: "arrow.right.arrow.left") { moving = true }
            } label: {
                Image(systemName: muted ? "mic.slash.circle.fill" : "ellipsis.circle")
                    .foregroundStyle(muted ? Color.red : Color.iris)
                    .frame(width: 38, height: 42).contentShape(.rect)
            }.buttonStyle(.borderless).disabled(applying)
            .accessibilityLabel("管理\(member.nickname)的通话")
            .confirmationDialog("\(title) · \(member.nickname)", isPresented: $asking, titleVisibility: .visible) {
                Button(title) {
                    applying = true
                    model.admin.request(["kind": "voice_mute", "id": member.id, "muted": !muted]) { result in
                        applying = false
                        if result == nil { model.error("未确认结果，请刷新名单。") }
                        model.send("refresh_community")
                    }
                }
            } message: {
                Text("对该成员的所有频道生效，不改变对方自己的麦克风设置。")
            }
            .sheet(isPresented: $moving) {
                NavigationStack {
                    VoiceDestination(member: member, source: source)
                        .toolbar { ToolbarItem(placement: .cancellationAction) { Button("取消") { moving = false } } }
                }.withNotices().presentationDetents([.medium, .large])
            }
            .onChange(of: source) { _, _ in moving = false; asking = false }
            .onChange(of: muted) { _, _ in asking = false }
        }
    }
}

// Only the returned visit and destination pair can move this connection.
// Reconnection or an intervening channel change invalidates the visit.
struct VoiceDestination: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    let member: Place.Occupant
    let source: String
    @State private var current: Entry?
    @State private var target: String?
    @State private var busy = false

    private func refresh() {
        guard !busy else { return }
        current = nil
        target = nil
        busy = true
        model.admin.request(["kind": "voice_destinations", "id": member.id]) { result in
            busy = false
            current = result.map(Entry.init).flatMap { $0.text("source") == source ? $0 : nil }
        }
    }

    private func move(_ instance: String) {
        guard !busy, let current, current.text("source") == source, !current.text("visit").isEmpty, !instance.isEmpty,
              current.items("destinations").contains(where: { $0.text("instance") == instance }) else { return }
        busy = true
        model.admin.request(["kind": "voice_move", "id": member.id,
                             "visit": current.text("visit"), "instance": instance]) { result in
            busy = false
            self.current = nil
            guard result != nil else {
                model.error("没有确认移动结果，请刷新通话信息。")
                return
            }
            model.send("refresh_community")
            dismiss()
        }
    }

    var body: some View {
        List {
            if let current {
                LabeledContent(member.nickname, value: current.text("name"))
                Section("移入频道") {
                    let choices = current.items("destinations")
                    if choices.isEmpty { Text("暂无可移入的频道").foregroundStyle(.secondary) }
                    ForEach(choices, id: \.instance) { row in
                        Button(row.text("name")) { target = row.instance }
                            .confirmationDialog("将\(member.nickname)从「\(current.text("name"))」移入「\(row.text("name"))」？",
                                isPresented: Binding(get: { target == row.instance }, set: { if !$0 { target = nil } }),
                                titleVisibility: .visible) {
                                    Button("移动") { move(row.instance) }
                                }
                    }
                }
            } else if busy { ProgressView() }
            else { Button("重新获取通话信息", action: refresh) }
        }
        .disabled(busy)
        .navigationTitle("移动语音频道")
        .toolbar { Button("刷新", systemImage: "arrow.clockwise", action: refresh).disabled(busy) }
        .task { refresh() }
    }
}

private extension Entry {
    var instance: String { text("instance") }
    var groupName: String { id == 1 ? "默认成员" : text("name") }
}

struct BatchMemberships: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    let users: [Entry]
    let finished: () -> Void
    @State private var roles = AdminPage("roles")
    @State private var changes: [Int64: Bool] = [:]
    @State private var confirm = false
    @State private var saving = false

    private var options: [Entry] {
        roles.rows.filter { $0.id > 2 && !$0.flag("protected") && $0.flag("can_edit_permissions")
            && model.account?.canEditPermissions($0, roles: roles.rows) == true }
    }

    private func save() {
        let ids = users.map(\.id)
        guard !saving, (1...100).contains(ids.count), Set(ids).count == ids.count,
              users.allSatisfy({ $0.flag("can_assign_roles") && $0.id != model.account?.id }),
              (1...16).contains(changes.count), Set(changes.keys).isSubset(of: options.map(\.id)) else {
            model.error("请选择有效的成员和 1 至 16 个自建用户组。")
            return
        }
        saving = true
        model.admin.request(["kind": "batch_roles", "users": ids, "add": changes.filter(\.value).keys.sorted(),
                             "remove": changes.filter { !$0.value }.keys.sorted()]) { result in
            saving = false
            guard let result else { return }
            let data = Entry(raw: result)
            model.failed = false
            model.message = "已调整 \(data.number("affected")) 位成员，\(data.number("unchanged")) 位无需更改。"
            finished()
            dismiss()
        }
    }

    var body: some View {
        Form {
            DisclosureGroup("已选择 \(users.count) 位成员") {
                ForEach(users) { user in Text("\(user.text("nickname")) · #\(user.id)") }
            }
            Section("自建用户组") {
                ForEach(options) { role in
                    Picker(role.groupName, selection: Binding<Bool?>(
                        get: { changes[role.id] },
                        set: { changes[role.id] = $0 }
                    )) {
                        Text("不变").tag(nil as Bool?)
                        Text("加入").tag(true as Bool?)
                        Text("移出").tag(false as Bool?)
                    }
                }
                if options.isEmpty && !roles.busy && !roles.failed { Text("没有可管理的自建用户组").foregroundStyle(.secondary) }
                if roles.busy || roles.failed { AdminFooter(page: roles) }
            }
        }
        .disabled(saving)
        .navigationTitle("批量管理用户组")
        .toolbar {
            Button("应用") { confirm = true }.disabled(saving || roles.busy || changes.isEmpty)
        }
        .confirmationDialog("为 \(users.count) 位成员调整 \(changes.count) 个用户组？", isPresented: $confirm, titleVisibility: .visible) {
            Button("应用更改", role: .destructive, action: save)
        } message: {
            Text("只有分组发生变化的成员需要重新登录，正在进行的通话也会断开。")
        }
        .task { roles.load(model) }
    }
}

struct GroupGifts: View {
    @Environment(Model.self) private var model
    @State private var catalog = AdminPage("catalog")
    @State private var groups: Entry?
    @State private var selection: Int64 = 0
    @State private var individual = false
    @State private var timed = false
    @State private var expiry = Date.now.addingTimeInterval(2_592_000)
    @State private var busy = false
    @State private var message = ""
    @State private var review: Review?

    private struct Review {
        let action: Fields
        let title: String
        let note: String
        let removing: Bool
    }

    private var chosen: Entry? { groups?.items("roles").first { $0.id == selection } }
    private var bindings: [Entry] { groups?.items("grants").filter { $0.number("role_id") == selection } ?? [] }

    private func load() {
        guard !busy else { return }
        busy = true
        groups = nil
        model.admin.request(["kind": "role_grants"]) { data in
            busy = false
            groups = data.map(Entry.init)
            if chosen == nil { selection = 0 }
        }
    }

    private func select(_ cosmetic: Entry, role: Entry) {
        guard !busy, selection == role.id, selection > 0, cosmetic.id > 0 else { return }
        var payload: Fields = ["kind": "distribute", "cosmetic_id": cosmetic.id,
                               "role_id": role.id, "mode": individual ? "individual" : "bind"]
        if timed {
            guard expiry > .now else { return model.error("到期时间须晚于现在。") }
            payload["expires_at"] = Int64(expiry.timeIntervalSince1970)
        }
        let title = (individual ? "批量发给个人" : "绑定用户组") + " · " + cosmetic.text("name")
        let note = individual ? "仅发给当前成员，离组后仍保留。" : "新成员自动获得，离组后收回组内授权。"
        let duration = timed ? expiry.formatted(date: .abbreviated, time: .shortened) + " 到期" : "长期"
        review = Review(action: payload, title: title,
            note: "\(role.groupName) · \(role.number("members")) 人 · \(duration)\n\(note)", removing: false)
    }

    private func submit(_ review: Review) {
        guard !busy else { return }
        busy = true
        model.admin.request(review.action) { result in
            busy = false
            guard let result else { return }
            message = review.removing ? "已解除绑定" : "已发放给 \(Entry(raw: result).number("affected")) 位成员"
            load()
        }
    }

    var body: some View {
        List {
            if !message.isEmpty { Text(message).foregroundStyle(Color.leaf) }
            if let groups {
                Section {
                    Picker("用户组", selection: $selection) {
                        Text("请选择").tag(Int64(0))
                        ForEach(groups.items("roles")) { row in
                            Text("\(row.groupName) · \(row.number("members")) 人").tag(row.id)
                        }
                    }
                    .onChange(of: selection) { message = "" }
                }
            } else if busy { ProgressView() }
            else { Button("重新载入用户组", action: load) }
            if let chosen {
                if !bindings.isEmpty {
                    Section("随组发放") {
                        ForEach(bindings) { binding in
                            HStack {
                                VStack(alignment: .leading) {
                                    Text(binding.text("name"))
                                    Text(binding.number("expires_at") > 0 ? binding.date("expires_at") : "长期")
                                        .font(.caption).foregroundStyle(.secondary)
                                }
                                Spacer()
                                Button("解除绑定", role: .destructive) {
                                    review = Review(action: ["kind": "unbind", "id": binding.id],
                                        title: "解除「\(binding.text("name"))」的绑定？",
                                        note: "仅收回「\(chosen.groupName)」提供的授权，个人发放不受影响。", removing: true)
                                }.buttonStyle(.borderless)
                            }
                        }
                    }
                }
                Section {
                    Picker("发放方式", selection: $individual) {
                        Text("绑定用户组").tag(false)
                        Text("批量发给个人").tag(true)
                    }.pickerStyle(.segmented)
                    Toggle("设置有效期", isOn: $timed)
                    if timed { DatePicker("到期时间", selection: $expiry, in: Date.now...) }
                } footer: {
                    Text(individual ? "只发给当前的成员，离组后保留。" : "新成员自动获得，离组后自动收回。")
                }
                Section("选择装扮") {
                    ForEach(catalog.rows) { item in
                        let bound = !individual && bindings.contains { $0.number("cosmetic_id") == item.id }
                        Button { select(item, role: chosen) } label: {
                            HStack {
                                Text(item.text("name"))
                                Spacer()
                                if bound { Text("已绑定").foregroundStyle(.secondary) }
                                else { Image(systemName: "gift") }
                            }
                        }.disabled(bound)
                    }
                    AdminFooter(page: catalog)
                }
            }
        }
        .disabled(busy)
        .navigationTitle("按组发放装扮")
        .task { load(); catalog.load(model) }
        .refreshable { load(); catalog.load(model) }
        .confirmationDialog(review?.title ?? "", isPresented: Binding(
            get: { review != nil }, set: { if !$0 { review = nil } }
        ), titleVisibility: .visible, presenting: review) { item in
            Button(item.removing ? "解除绑定" : "确认发放", role: item.removing ? .destructive : nil) { submit(item) }
        } message: { item in Text(item.note) }
    }
}
