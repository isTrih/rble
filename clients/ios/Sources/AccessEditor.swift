import SwiftUI

private let labels = ["连接语音", "查看成员", "管理账号", "管理邀请", "管理角色", "管理装扮库", "发放与回收装扮",
                      "查看审计", "查看频道", "发送消息", "创建话题", "上传媒体", "提及全员", "管理消息",
                      "发布配置", "发布版本", "管理插件", "管理机器人", "查看成员 IP", "管理频道", "公共置顶", "管理媒体", "查看运行状态", "上传频道文件"]
private let scoped = [0, 8, 9, 10, 11, 12, 13, 20, 23]

private func manageable(_ role: Entry, by user: Account?, roles: [Entry]) -> Bool {
    guard let user, user.has(4), role.id != 1 else { return false }
    if role.id == 2 { return user.roles.contains(2) }
    let highest = roles.filter { user.roles.contains($0.id) }.map { $0.number("priority") }.max() ?? 0
    return role.number("priority") < highest && role.number("permissions") & ~(Int64(user.permissions) ?? 0) == 0
}

extension Account {
    func canEditPermissions(_ role: Entry, roles list: [Entry]) -> Bool {
        guard has(4), role.id != 2 else { return false }
        if role.id == 1 { return roles.contains(2) && role.flag("can_edit_permissions") }
        guard !role.flag("protected") else { return false }
        if role.raw["can_edit_permissions"] != nil { return role.flag("can_edit_permissions") }
        return manageable(role, by: self, roles: list)
    }

    func canOverride(_ subject: String, id: Int64) -> Bool {
        has(4) && id > 0 && (subject == "user" ||
            (subject == "role" && id != 2 && (id != 1 || roles.contains(2))))
    }
}

struct RoleList: View {
    @Environment(Model.self) private var model
    @State private var page = AdminPage("roles")
    @State private var adding = false
    var body: some View {
        List {
            ForEach(page.rows) { row in
                NavigationLink {
                    RoleEditor(page: page, original: row)
                } label: {
                    HStack {
                        VStack(alignment: .leading) {
                            Text(row.id == 1 ? "默认成员" : row.text("name")).font(.headline)
                            Text("#\(row.id) · 优先级 \(row.number("priority"))").font(.caption).foregroundStyle(.secondary)
                        }
                        Spacer()
                        if model.account?.canEditPermissions(row, roles: page.rows) != true {
                            Image(systemName: "lock.fill").foregroundStyle(.secondary).accessibilityLabel("只读")
                        }
                    }
                }
            }
            AdminFooter(page: page)
        }
        .navigationTitle("角色与权限")
        .toolbar { Button("创建角色", systemImage: "plus") { adding = true } }
        .navigationDestination(isPresented: $adding) { RoleEditor(page: page, original: nil) }
        .task { page.load(model) }.refreshable { page.load(model) }
    }
}

private struct RoleEditor: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    let page: AdminPage
    let original: Entry?
    @State private var name = ""
    @State private var priority = "10"
    @State private var mask: Int64 = 0
    @State private var metadata = "{}"
    @State private var confirmDefault = false
    @State private var deleting = false
    private var member: Bool { original?.id == 1 }

    private var readOnly: Bool {
        guard let role = original else { return model.account?.has(4) != true }
        return model.account?.canEditPermissions(role, roles: page.rows) != true
    }

    private func save() {
        guard !readOnly, !page.busy else { return }
        guard let level = Int(priority), member ? level == 0 : (1...999999).contains(level),
              let data = Entry.parse(metadata) else {
            model.error("请检查优先级和扩展资料。"); return
        }
        let body: Fields = ["name": name, "priority": level, "permissions": String(mask), "metadata": data]
        var action: Fields = ["kind": "role", "body": body]
        if let original { action["id"] = original.id }
        page.mutate(model, action) { dismiss() }
    }

    var body: some View {
        Form {
            if member {
                Section {
                    Text(readOnly ? "仅 Owner 可修改默认成员权限。" : "适用于所有现有成员和新成员。频道和个人的权限覆写仍会生效。")
                        .font(.subheadline).foregroundStyle(.secondary)
                }
            } else {
                Section {
                    TextField("角色名称", text: $name)
                    LabeledContent("优先级") {
                        TextField("1–999999", text: $priority).multilineTextAlignment(.trailing).keyboardType(.numberPad)
                    }
                }
            }
            Section("权限") {
                ForEach(labels.indices, id: \.self) { index in
                    let bit = Int64(1) << index
                    Toggle(labels[index], isOn: Binding(
                        get: { mask & bit != 0 },
                        set: { mask = $0 ? mask | bit : mask & ~bit }
                    )).disabled(index == 18 || model.account?.has(index) != true)
                }
            }
            if !member {
                Section("扩展资料 · JSON") {
                    TextEditor(text: $metadata).font(.body.monospaced()).frame(minHeight: 100)
                }
            }
            if let original, original.id > 2, !readOnly, original.flag("can_edit_permissions") {
                Section {
                    Button("删除用户组", role: .destructive) { deleting = true }
                        .confirmationDialog("删除「\(original.text("name"))」？涉及 \(original.number("member_count")) 位成员。",
                                            isPresented: $deleting, titleVisibility: .visible) {
                            Button("删除用户组", role: .destructive) {
                                page.mutate(model, ["kind": "delete_role", "id": original.id]) { dismiss() }
                            }
                        } message: {
                            Text("同时移除该组的权限覆写和装扮绑定，保留个人发放。受影响的成员需要重新登录。")
                        }
                }
            }
        }
        .disabled(readOnly || page.busy)
        .navigationTitle(member ? "默认成员" : original == nil ? "创建角色" : name)
        .onAppear {
            if let original {
                name = original.text("name")
                priority = String(original.number("priority"))
                mask = original.number("permissions")
                metadata = original.json("metadata")
            }
        }
        .toolbar {
            if !readOnly {
                Button("保存") {
                    if member { confirmDefault = true } else { save() }
                }.disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || page.busy ||
                    (member && mask == original?.number("permissions")))
            }
        }
        .confirmationDialog("将默认权限应用到所有现有成员和新成员？", isPresented: $confirmDefault, titleVisibility: .visible) {
            Button("应用默认权限", role: .destructive) { save() }
        }
    }
}

struct RoleAssignment: View {
    @Environment(Model.self) private var model
    let member: Entry
    let users: AdminPage
    @State private var roles = AdminPage("roles")
    @State private var selected: Entry?
    @State private var assigned = Set<Int64>()

    var body: some View {
        List {
            ForEach(roles.rows.filter { $0.id != 1 }) { role in
                Button { selected = role } label: {
                    HStack {
                        Text(role.text("name"))
                        Spacer()
                        if assigned.contains(role.id) { Image(systemName: "checkmark") }
                    }
                }.disabled(users.busy || !manageable(role, by: model.account, roles: roles.rows))
            }
            AdminFooter(page: roles)
        }
        .navigationTitle("分配角色")
        .task {
            assigned = Set((member.raw["roles"] as? [NSNumber] ?? []).map(\.int64Value))
            roles.load(model)
        }
        .confirmationDialog("变更角色并使此成员重新登录？", isPresented: Binding(
            get: { selected != nil }, set: { if !$0 { selected = nil } }
        ), titleVisibility: .visible, presenting: selected) { role in
            let choices = member.raw["roles"] == nil ? [true, false] : [!assigned.contains(role.id)]
            ForEach(choices, id: \.self) { grant in
                Button((grant ? "授予 " : "移除 ") + role.text("name"), role: .destructive) {
                    users.mutate(model, ["kind": "assign", "user": member.id, "role": role.id, "grant": grant]) {
                        if grant { assigned.insert(role.id) } else { assigned.remove(role.id) }
                    }
                }
            }
        }
    }
}

private let scopes = ["server": "服务器", "channel": "频道", "group": "分组", "resource": "资源"]
struct OverrideList: View {
    @Environment(Model.self) private var model
    @State private var page = AdminPage("overrides")
    @State private var adding = false

    var body: some View {
        List {
            ForEach(page.rows) { rule in
                NavigationLink { OverrideEditor(page: page, rule: rule) } label: {
                    VStack(alignment: .leading) {
                        Text("\(scopes[rule.text("scope")] ?? "") #\(rule.number("resource"))")
                        Text("\(rule.text("subject") == "user" ? "成员" : "角色") #\(rule.number("subject_id"))")
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                }
            }
            AdminFooter(page: page)
        }
        .navigationTitle("权限覆写")
        .toolbar { Button("新建规则", systemImage: "plus") { adding = true } }
        .navigationDestination(isPresented: $adding) { OverrideEditor(page: page, rule: nil) }
        .task { page.load(model) }.refreshable { page.load(model) }
    }
}

private struct OverrideEditor: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    let page: AdminPage
    let rule: Entry?
    @State private var scope = "channel"
    @State private var resource = "0"
    @State private var subject = "role"
    @State private var target = "1"
    @State private var allow: Int64 = 0
    @State private var deny: Int64 = 0
    @State private var removing = false

    private var editable: Bool {
        guard let actor = model.account, let bits = Int64(actor.permissions),
              actor.canOverride(subject, id: Int64(target) ?? 0) else { return false }
        return ((rule?.number("allow") ?? 0) | (rule?.number("deny") ?? 0)) & ~bits == 0
    }

    private func save(clear: Bool) {
        guard editable, !page.busy else { return }
        guard let number = Int64(resource), let id = Int64(target), id > 0 else { model.error("请填写有效 ID。"); return }
        let body: Fields = ["scope": scope, "resource": number, "subject": subject, "subject_id": id,
                            "allow": clear ? "0" : String(allow), "deny": clear ? "0" : String(deny)]
        page.mutate(model, ["kind": "override", "body": body]) { dismiss() }
    }

    var body: some View {
        Form {
            Section {
                Picker("范围", selection: $scope) {
                    ForEach(["channel", "server", "group", "resource"], id: \.self) { Text(scopes[$0] ?? "").tag($0) }
                }.onChange(of: scope) { _, value in if rule == nil { resource = value == "server" ? "1" : "0" } }
                if scope == "channel", let places = model.places {
                    Picker("频道", selection: $resource) {
                        ForEach(places.compactMap { $0.id == nil ? nil : $0 }, id: \.instance) { place in
                            Text(place.name).tag(String(place.id ?? 0))
                        }
                    }
                } else { TextField("资源 ID", text: $resource).keyboardType(.numberPad) }
                Picker("对象", selection: $subject) { Text("角色").tag("role"); Text("成员").tag("user") }
                LabeledContent("对象 ID") {
                    TextField("ID", text: $target).keyboardType(.numberPad).multilineTextAlignment(.trailing)
                }
            }.disabled(rule != nil)
            if subject == "role", !editable, let id = Int64(target), id == 1 || id == 2 {
                Text(id == 2 ? "Owner 权限不可覆写。" : "仅 Owner 可覆写默认成员权限。").foregroundStyle(.secondary)
            }
            ForEach(scoped, id: \.self) { index in
                let bit = Int64(1) << index
                Picker(labels[index], selection: Binding(
                    get: { deny & bit != 0 ? -1 : allow & bit != 0 ? 1 : 0 },
                    set: { next in
                        allow = next == 1 ? allow | bit : allow & ~bit
                        deny = next == -1 ? deny | bit : deny & ~bit
                    }
                )) { Text("继承").tag(0); Text("允许").tag(1); Text("拒绝").tag(-1) }.disabled(!editable || model.account?.has(index) != true)
            }
            if rule != nil && editable { Button("移除规则", role: .destructive) { removing = true } }
        }
        .navigationTitle("访问规则")
        .onAppear {
            if let rule {
                scope = rule.text("scope")
                resource = String(rule.number("resource"))
                subject = rule.text("subject")
                target = String(rule.number("subject_id"))
                allow = rule.number("allow")
                deny = rule.number("deny")
            }
        }
        .toolbar { Button("保存") { save(clear: false) }.disabled(!editable || page.busy || (allow | deny) == 0) }
        .confirmationDialog("移除访问规则？", isPresented: $removing, titleVisibility: .visible) {
            Button("恢复继承", role: .destructive) { save(clear: true) }
        }
    }
}
