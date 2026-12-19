import SwiftUI

private let scopes = ["global", "level", "role", "group", "platform", "user", "device"]
private let scopeNames = ["全员", "等级区间", "角色", "成员组", "平台与版本", "单个成员", "单个设备"]
private let platforms = ["windows", "macos", "ios", "android"]
private let platformNames = ["Windows", "macOS", "iOS", "Android"]

private extension Entry {
    var summary: String {
        let target = Entry(raw: object("target"))
        let detail: String = switch target.text("kind") {
        case "level": "等级 \(target.number("min"))–\(target.number("max"))"
        case "role": "角色 #\(target.number("role"))"
        case "group": "成员组 · \((target.raw["members"] as? [NSNumber])?.count ?? 0) 人"
        case "platform": [target.text("platform"), target.text("version")].joined(separator: " ")
        case "device": "#\(target.number("account")) / \(target.text("device_id"))"
        case "user": "成员 #\(target.number("account"))"
        default: "全员"
        }
        return detail + " · " + (Double(number("rollout")) / 10000).formatted(.percent.precision(.fractionLength(0...2)))
    }
}

struct RemoteConfigAdmin: View {
    @Environment(Model.self) private var model
    @State private var document: Entry?
    @State private var rules: [Fields] = []
    @State private var busy = false
    @State private var dirty = false
    @State private var editing: Int?
    @State private var result: Entry?
    @State private var confirm = ""
    @State private var action: Fields = [:]
    @State private var account = ""
    @State private var device = ""
    @State private var simulate = false
    @State private var date = Date()

    private func send(_ op: Fields, preview: Bool = false) {
        guard !busy, model.account?.has(14) == true else { return }
        busy = true
        model.admin.request(op) { data in
            busy = false
            guard let data else { return }
            let row = Entry(raw: data)
            if preview { result = row; return }
            guard let list = data["rules"] as? [Fields], data["revision"] is NSNumber else { return }
            document = row
            rules = list
            result = nil
            dirty = false
        }
    }

    private func reload() {
        let request = ["kind": "client_config"]
        if dirty {
            action = request
            confirm = "放弃草稿并重新载入？"
        } else { send(request) }
    }

    private func changed() {
        dirty = true
        result = nil
    }

    private func preview() {
        var body: Fields = ["rules": rules]
        if !account.isEmpty || !device.isEmpty {
            guard let id = Int64(account), !device.isEmpty else { model.error("请同时填写成员和设备 ID。"); return }
            body["account"] = id
            body["device_id"] = device
        }
        if simulate { body["at"] = Int64(date.timeIntervalSince1970) }
        send(["kind": "preview_config", "body": body], preview: true)
    }

    @ViewBuilder private var previewSection: some View {
        Section("预览草稿") {
            if let user = model.account, user.has(1), user.has(2) {
                DisclosureGroup("指定其他设备") {
                    TextField("成员 ID", text: $account).keyboardType(.numberPad)
                    TextField("设备 ID", text: $device).textInputAutocapitalization(.never).autocorrectionDisabled()
                }
            }
            Toggle("模拟生效时间", isOn: $simulate)
            if simulate { DatePicker("时间", selection: $date) }
            Button(account.isEmpty && device.isEmpty ? "在本机预览" : "预览指定设备", systemImage: "eye", action: preview)
            if let result {
                let matched = result.raw["matched"] as? [String] ?? []
                let snapshot = Entry(raw: result.object("snapshot"))
                let data = Entry(raw: snapshot.object("settings"))
                LabeledContent("命中规则", value: matched.isEmpty ? "内置默认" : matched.joined(separator: " → "))
                if !data.text("welcome").isEmpty, Entry(raw: data.object("features")).raw["welcome"] as? Bool != false {
                    Text(verbatim: data.text("welcome")).font(.headline)
                }
                if snapshot.flag("icon_update_required") { Text("需更新图标库，暂用默认图标。") }
                if snapshot.number("next_change") > 0 { LabeledContent("下次变化", value: snapshot.date("next_change")) }
                DisclosureGroup("合并结果") {
                    Text(verbatim: snapshot.json("settings")).font(.footnote.monospaced()).textSelection(.enabled)
                }
            }
        }
        .onChange(of: account) { result = nil }
        .onChange(of: device) { result = nil }
        .onChange(of: simulate) { result = nil }
        .onChange(of: date) { result = nil }
    }

    @ViewBuilder private func policy(_ doc: Entry) -> some View {
        let revision = doc.number("revision")
        Section("当前版本 \(revision)\(dirty ? " · 未发布" : "")") {
            ForEach(rules.indices, id: \.self) { i in
                let rule = Entry(raw: rules[i])
                Button { editing = i } label: {
                    VStack(alignment: .leading) {
                        Text(verbatim: rule.text("id")).foregroundStyle(.primary)
                        Text(rule.summary).font(.footnote).foregroundStyle(.secondary)
                    }
                }
            }.onDelete { indices in rules.remove(atOffsets: indices); changed() }
            Button("添加规则", systemImage: "plus") { editing = rules.count }.disabled(rules.count >= 128)
        }
        previewSection
        Section {
            Button("发布配置", systemImage: "paperplane") {
                action = ["kind": "publish_config", "body": ["expected_revision": revision, "rules": rules] as Fields]
                confirm = "立即向在线设备发布这份草稿？"
            }.disabled(!dirty)
        }
        if revision > 0 {
            Section("发布历史") {
                ForEach(doc.items("history") + [Entry(raw: [:])], id: \.configRevision) { row in
                    let number = row.configRevision
                    if number < revision {
                        Button {
                            action = ["kind": "restore_config", "expected_revision": revision, "revision": number]
                            confirm = "放弃草稿并将版本 \(number) 作为新版本发布？"
                        } label: {
                            HStack {
                                Text(number == 0 ? "恢复内置默认" : "恢复版本 \(number)")
                                Spacer()
                                if number != 0 { Text(row.date("published_at")).font(.footnote).foregroundStyle(.secondary) }
                            }
                        }
                    }
                }
            }
        }
    }

    var body: some View {
        List {
            if model.account?.has(14) == true {
                if let document { policy(document) }
                else if !busy { Button("重新载入", action: reload) }
            }
        }
        .disabled(busy)
        .overlay { if busy { ProgressView() } }
        .navigationTitle("客户端云控")
        .toolbar { Button("刷新", systemImage: "arrow.clockwise", action: reload).disabled(busy) }
        .task { if document == nil { reload() } }
        .navigationDestination(item: $editing) { index in
            ThemeRuleEditor(rule: Entry(raw: rules.indices.contains(index) ? rules[index] : [:])) { saved in
                guard !rules.indices.contains(where: { $0 != index && rules[$0]["id"] as? String == saved["id"] as? String }) else {
                    model.error("规则标识已存在。"); return false
                }
                if index == rules.count { rules.append(saved) }
                else if rules.indices.contains(index) { rules[index] = saved }
                changed()
                return true
            }
        }
        .confirmationDialog(confirm, isPresented: Binding(get: { !confirm.isEmpty }, set: { if !$0 { confirm = "" } }), titleVisibility: .visible) {
            Button("确认", role: .destructive) { send(action) }
        }
    }
}

private extension Entry {
    var configRevision: Int64 { number("revision") }
}

private struct ThemeRuleEditor: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    let rule: Entry
    let commit: (Fields) -> Bool
    @State private var loaded = false
    @State private var id = ""
    @State private var priority = "0"
    @State private var rollout = "100"
    @State private var kind = "global"
    @State private var minLevel = "1"
    @State private var maxLevel = "99"
    @State private var role = ""
    @State private var members = ""
    @State private var account = ""
    @State private var device = ""
    @State private var platform = "ios"
    @State private var version = ""
    @State private var scheduled = false
    @State private var timed = false
    @State private var start = Date()
    @State private var end = Date().addingTimeInterval(86400)
    @State private var welcome = ""
    @State private var accent = ""
    @State private var tint = ""
    @State private var font = ""
    @State private var preset = ""
    @State private var extra = "{}"

    private var target: Fields? {
        var target: Fields = ["kind": kind]
        switch kind {
        case "level":
            guard let min = UInt32(minLevel), let max = UInt32(maxLevel), min <= max else { return nil }
            target["min"] = min; target["max"] = max
        case "role":
            guard let number = Int64(role), number > 0 else { return nil }
            target["role"] = number
        case "group":
            let parts = members.split { $0.isWhitespace || $0 == "," || $0 == "，" }
            let ids = parts.compactMap { Int64($0) }
            guard !ids.isEmpty, ids.count == parts.count, Set(ids).count == ids.count else { return nil }
            target["members"] = ids
        case "platform":
            target["platform"] = platform
            if !version.isEmpty { target["version"] = version }
        case "user", "device":
            guard let number = Int64(account), kind != "device" || !device.isEmpty else { return nil }
            target["account"] = number
            if kind == "device" { target["device_id"] = device }
        default: break
        }
        return target
    }

    private func load() {
        guard !loaded else { return }
        loaded = true
        account = model.account.map { String($0.id) } ?? ""
        guard !rule.raw.isEmpty else { return }
        id = rule.text("id")
        let t = Entry(raw: rule.object("target"))
        kind = t.text("kind")
        if kind == "level" { minLevel = String(t.number("min")); maxLevel = String(t.number("max")) }
        if kind == "platform" { platform = t.text("platform"); version = t.text("version") }
        if t.number("account") != 0 { account = String(t.number("account")) }
        if kind == "role" { role = String(t.number("role")) }
        device = t.text("device_id")
        members = (t.raw["members"] as? [NSNumber] ?? []).map(\.stringValue).joined(separator: ", ")
        priority = String(rule.number("priority"))
        rollout = String(Double(rule.number("rollout")) / 100)
        scheduled = rule.number("starts_at") > 0
        timed = rule.number("ends_at") > 0
        if scheduled { start = Date(timeIntervalSince1970: Double(rule.number("starts_at"))) }
        if timed { end = Date(timeIntervalSince1970: Double(rule.number("ends_at"))) }
        var rest = rule.object("settings")
        // Keep explicit nulls and future metadata in the advanced section.
        if let text = rest["welcome"] as? String, !text.isEmpty { welcome = text; rest.removeValue(forKey: "welcome") }
        if let type = rest["font"] as? String { font = type; rest.removeValue(forKey: "font") }
        if var colors = rest["colors"] as? Fields {
            if let value = colors["accent"] as? String { accent = value; colors.removeValue(forKey: "accent") }
            if let value = colors["tint"] as? String { tint = value; colors.removeValue(forKey: "tint") }
            rest["colors"] = colors.isEmpty ? nil : colors
        }
        if let icon = rest["icon"] as? Fields, let value = icon["preset_icon_id"] as? String,
           ["default","mint","sunset"].contains(value), Set(icon.keys).isSubset(of: ["preset_icon_id","min_icon_pack_version"]),
           (icon["min_icon_pack_version"] as? Int) == (value == "default" ? 1 : 2) {
            preset = value
            rest.removeValue(forKey: "icon")
        }
        extra = Entry(raw: ["data": rest]).json("data")
    }

    private func save() {
        guard let target, !id.isEmpty, let rank = Int16(priority), let portion = Double(rollout), (0...100).contains(portion),
              !(scheduled && timed && start >= end), var settings = Entry.parse(extra) else {
            model.error("请检查规则标识、生效范围、优先级、灰度和扩展设置。"); return
        }
        if !welcome.isEmpty { settings["welcome"] = welcome }
        if !font.isEmpty { settings["font"] = font }
        var colors = settings["colors"] as? Fields ?? [:]
        if !accent.isEmpty { colors["accent"] = accent }
        if !tint.isEmpty { colors["tint"] = tint }
        if !colors.isEmpty { settings["colors"] = colors }
        if !preset.isEmpty {
            settings["icon"] = ["preset_icon_id": preset, "min_icon_pack_version": preset == "default" ? 1 : 2] as Fields
        }
        var result: Fields = ["id": id, "priority": rank, "rollout": Int((portion * 100).rounded()),
                              "target": target, "settings": settings]
        if scheduled { result["starts_at"] = Int64(start.timeIntervalSince1970) }
        if timed { result["ends_at"] = Int64(end.timeIntervalSince1970) }
        if commit(result) { dismiss() }
    }

    @ViewBuilder private var audience: some View {
        Section("生效对象") {
            Picker("范围", selection: $kind) {
                ForEach(scopes.indices, id: \.self) { i in Text(scopeNames[i]).tag(scopes[i]) }
            }
            switch kind {
            case "level":
                TextField("最低等级", text: $minLevel).keyboardType(.numberPad)
                TextField("最高等级", text: $maxLevel).keyboardType(.numberPad)
            case "role": TextField("角色 ID", text: $role).keyboardType(.numberPad)
            case "group": TextField("成员 ID，用逗号分隔", text: $members, axis: .vertical)
            case "platform":
                Picker("客户端", selection: $platform) {
                    ForEach(platforms.indices, id: \.self) { i in Text(platformNames[i]).tag(platforms[i]) }
                }
                TextField("版本范围，如 >=0.1.0, <1.0.0", text: $version)
            case "user", "device":
                TextField("成员 ID", text: $account).keyboardType(.numberPad)
                if kind == "device" { TextField("设备 ID", text: $device) }
            default: EmptyView()
            }
        }
    }

    var body: some View {
        Form {
            Section {
                TextField("规则标识，如 weekend", text: $id)
                LabeledContent("层内优先级") { TextField("0", text: $priority).multilineTextAlignment(.trailing) }
                LabeledContent("灰度比例 (%)") { TextField("100", text: $rollout).keyboardType(.decimalPad).multilineTextAlignment(.trailing) }
            }
            audience
            Section("时间") {
                Toggle("定时开始", isOn: $scheduled)
                if scheduled { DatePicker("开始", selection: $start) }
                Toggle("定时结束", isOn: $timed)
                if timed { DatePicker("结束", selection: $end) }
            }
            Section("外观") {
                TextField("欢迎语", text: $welcome, axis: .vertical)
                TextField("主题色，如 #4050C0", text: $accent)
                TextField("浅色底，如 #E7E9FF", text: $tint)
                Picker("字体", selection: $font) {
                    Text("继承").tag(""); Text("系统").tag("system"); Text("圆体").tag("rounded"); Text("等宽").tag("mono")
                }
                Picker("应用图标", selection: $preset) {
                    Text("继承或高级设置").tag(""); Text("经典").tag("default"); Text("薄荷").tag("mint"); Text("落日").tag("sunset")
                }
            }
            Section {
                DisclosureGroup("高级设置 · JSON") {
                    TextEditor(text: $extra).font(.footnote.monospaced()).frame(minHeight: 140)
                }
            }
        }
        .navigationTitle(rule.raw.isEmpty ? "添加规则" : "编辑规则")
        .textInputAutocapitalization(.never).autocorrectionDisabled()
        .toolbar { Button("存入草稿", action: save) }
        .onAppear(perform: load)
    }
}
