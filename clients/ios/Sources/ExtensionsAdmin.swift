import CryptoKit
import SwiftUI
import UniformTypeIdentifiers

private let groups = ["channels", "events", "capabilities", "hooks"]
private let groupLabels = ["channels": "授权频道", "events": "订阅事件", "capabilities": "能力", "hooks": "同步钩子"]

private extension Entry {
    var version: String { Entry(raw: object("manifest")).text("version") }
    var status: Entry { Entry(raw: object("status")) }
    var stateLabel: String {
        if version.isEmpty { return number("expires_at") <= Int64(Date.now.timeIntervalSince1970) ? "已过期" : "有效" }
        if !flag("enabled") { return "已停用" }
        return status.flag("tripped") ? "已熔断" : "运行中"
    }
}

struct ExtensionsAdmin: View {
    @Environment(Model.self) private var model
    let plugins: Bool
    @State private var inventory: Entry?
    @State private var loading = false

    private func load() {
        guard !loading, model.account?.has(plugins ? 16 : 17) == true else { return }
        loading = true
        model.admin.request(["kind": "extensions", "plugins": plugins]) { data in
            loading = false
            inventory = data.map(Entry.init)
        }
    }

    var body: some View {
        List {
            if let inventory {
                let options = Entry(raw: inventory.object("options"))
                NavigationLink {
                    ExtensionForm(plugins: plugins, options: options, item: nil, reload: load)
                } label: {
                    Label(plugins ? "安装插件" : "新建机器人", systemImage: "plus.circle")
                }
                ForEach(inventory.items("items")) { item in
                    NavigationLink {
                        ExtensionForm(plugins: plugins, options: options, item: item, reload: load)
                    } label: {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(verbatim: item.text("name")).font(.headline)
                            Text(plugins ? "v\(item.version) · \(item.stateLabel) · \(item.status.number("calls")) 次调用"
                                 : "\(item.stateLabel) · \(item.date("expires_at")) 到期").font(.footnote).foregroundStyle(.secondary)
                        }
                    }
                }
            } else if !loading { Button("重新载入", action: load) }
            if loading { ProgressView() }
        }
        .navigationTitle(plugins ? "插件" : "机器人")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar { Button("刷新", systemImage: "arrow.clockwise", action: load).disabled(loading) }
        .task { if inventory == nil { load() } }
        .refreshable { load() }
    }
}

struct ModuleFile: Sendable {
    let name: String
    let encoded: String
    let digest: String

    @concurrent static func read(_ url: URL) async throws -> ModuleFile {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let file = try FileHandle(forReadingFrom: url)
        defer { try? file.close() }
        let limit = 1024 * 1024
        var data = Data()
        while let block = try file.read(upToCount: min(65536, limit + 1 - data.count)), !block.isEmpty {
            data.append(block)
            guard data.count <= limit else { throw CocoaError(.fileReadTooLarge) }
        }
        guard data.starts(with: [0, 97, 115, 109, 1, 0, 0, 0]) else { throw CocoaError(.fileReadCorruptFile) }
        let hash = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
        return ModuleFile(name: url.lastPathComponent, encoded: data.base64EncodedString(), digest: hash)
    }
}

private struct ExtensionForm: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    let plugins: Bool
    let options: Entry
    let item: Entry?
    let reload: () -> Void

    @State private var initialized = false
    @State private var name = ""
    @State private var version = "1.0.0"
    @State private var days = "30"
    @State private var selected: [String: Set<String>] = [:]
    @State private var roleIDs = ""
    @State private var cosmeticIDs = ""
    @State private var config = "{}"
    @State private var pick = false
    @State private var file: ModuleFile?
    @State private var busy = false
    @State private var confirmation = ""
    @State private var operation: Fields = [:]

    private var editable: Bool { item == nil || (plugins && item?.number("sponsor") == model.account?.id) }
    private var manifest: Entry { Entry(raw: item?.object("manifest") ?? [:]) }
    private var digest: String { file?.digest ?? manifest.text("sha256") }

    private func setup() {
        guard !initialized else { return }
        initialized = true
        guard let item else { return }
        name = item.text("name")
        version = item.version
        config = manifest.json("config")
        roleIDs = (manifest.raw["roles"] as? [NSNumber] ?? []).map(\.stringValue).joined(separator: ", ")
        cosmeticIDs = (manifest.raw["cosmetics"] as? [NSNumber] ?? []).map(\.stringValue).joined(separator: ", ")
        for key in groups {
            let source = key == "hooks" ? manifest.raw : item.object("scope")
            selected[key] = Set(source[key] as? [String] ?? [])
        }
    }

    private func binding(_ group: String, _ key: String) -> Binding<Bool> {
        Binding {
            selected[group]?.contains(key) == true
        } set: { on in
            if on { selected[group, default: []].insert(key) }
            else { selected[group, default: []].remove(key) }
        }
    }

    private func ask(_ title: String, _ action: Fields) {
        operation = action
        confirmation = title
    }

    private func submit() {
        guard !busy, !operation.isEmpty else { return }
        busy = true
        let action = operation
        operation = [:]
        model.admin.request(action) { data in
            busy = false
            if data != nil { dismiss(); reload() }
        }
    }

    private func change(_ item: Entry, _ op: String, _ label: String) {
        ask(label + " “" + name + "”？", ["kind": "plugin", "action": op, "id": item.id, "revision": item.number("revision")])
    }

    private func ids(_ raw: String) -> [Int64]? {
        let pieces = raw.split { $0 == "," || $0 == "，" || $0.isWhitespace }
        let ids = pieces.compactMap { Int64($0) }.filter { $0 > 0 }
        return ids.count == pieces.count ? ids : nil
    }

    private func review() {
        let scope = Dictionary(uniqueKeysWithValues: groups.prefix(3).map { ($0, selected[$0, default: []].sorted()) })
        let title = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !title.isEmpty else { model.error("请填写名称。"); return }
        if !plugins {
            guard let days = Int(days), (1...365).contains(days) else { model.error("有效期为 1 到 365 天。"); return }
            if let item {
                ask("轮换后旧令牌立即失效，现有连接会断开。", ["kind": "rotate_bot", "id": item.id,
                    "revision": item.number("revision"), "valid_days": days])
            } else {
                let body: Fields = ["name": title, "scope": scope, "valid_days": days]
                ask("为“\(title)”生成令牌？", ["kind": "create_bot", "body": body])
            }
            return
        }
        guard !digest.isEmpty, let config = Entry.parse(config),
              let roles = ids(roleIDs), let cosmetics = ids(cosmeticIDs) else {
            model.error("请检查 WASM 文件、白名单 ID 和配置 JSON。"); return
        }
        let manifest: Fields = ["abi": 1, "scope": scope, "hooks": selected["hooks", default: []].sorted(),
            "version": version, "sha256": digest, "roles": roles, "cosmetics": cosmetics, "config": config]
        var body: Fields = ["name": title, "manifest": manifest, "revision": item?.number("revision") ?? 0]
        if let file { body["module"] = file.encoded }
        var command: Fields = ["kind": "save_plugin", "body": body]
        if let item { command["id"] = item.id }
        ask("确认授权并启用“\(title)”？", command)
    }

    @ViewBuilder private func selection(_ group: String) -> some View {
        let choices = options.items(group)
        let missing = selected[group, default: []].subtracting(choices.map { $0.text("key") })
        if !choices.isEmpty || !missing.isEmpty {
            Section(groupLabels[group] ?? group) {
                DisclosureGroup("已选 \(selected[group, default: []].count) 项") {
                    ForEach(Array(choices.enumerated()), id: \.offset) { _, choice in
                        let key = choice.text("key")
                        if editable || selected[group]?.contains(key) == true {
                            Toggle(choice.text("label"), isOn: binding(group, key)).disabled(!editable)
                        }
                    }
                    ForEach(missing.sorted(), id: \.self) { key in
                        Toggle("已失效 · \(key)", isOn: binding(group, key)).disabled(!editable)
                    }
                }
            }
        }
    }

    @ViewBuilder private func details(_ item: Entry) -> some View {
        Section("状态") {
            LabeledContent("当前状态", value: item.stateLabel)
            LabeledContent("最后访问", value: item.date("last_used"))
            LabeledContent("修订", value: String(item.number("revision")))
            if plugins {
                LabeledContent("调用次数", value: String(item.status.number("calls")))
                LabeledContent("最近耗时", value: "\(item.status.number("last_us")) µs")
                LabeledContent("最近消耗", value: "\(item.status.number("last_fuel")) Fuel")
                if !item.items("errors").isEmpty {
                    DisclosureGroup("错误记录") {
                        ForEach(Array(item.items("errors").enumerated()), id: \.offset) { _, e in
                            LabeledContent(e.text("code"), value: e.date("at"))
                        }
                    }
                }
            } else { LabeledContent("到期时间", value: item.date("expires_at")) }
        }
    }


    @ViewBuilder private var module: some View {
        Section("WASM · ABI 1") {
            TextField("版本号", text: $version).disabled(!editable)
            if editable {
                Button(file?.name ?? (item == nil ? "选择文件，最大 1 MiB" : "替换文件（可选）"), systemImage: "doc.badge.plus") { pick = true }
            }
            if !digest.isEmpty {
                Text(verbatim: "SHA-256 · " + digest).font(.footnote.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
            }
        }
        if selected["capabilities"]?.contains("roles") == true {
            Section("可授予角色 ID，用逗号分隔") { TextField("角色 ID", text: $roleIDs).disabled(!editable) }
        }
        if selected["capabilities"]?.contains("cosmetics") == true {
            Section("可发放装扮 ID，用逗号分隔") { TextField("装扮 ID", text: $cosmeticIDs).disabled(!editable) }
        }
        Section("配置 JSON · 勿填密钥") {
            TextEditor(text: $config).frame(minHeight: 80).font(.body.monospaced())
                .textInputAutocapitalization(.never).autocorrectionDisabled().disabled(!editable)
        }
    }

    @ViewBuilder private var actions: some View {
        Section {
            if editable || !plugins {
                Button(plugins ? "保存并启用" : (item == nil ? "生成令牌" : "轮换令牌"), action: review)
            }
            if let item {
                if plugins {
                    if item.flag("enabled") {
                        Button("热重载") { change(item, "reload", "热重载") }
                        Button("停用") { change(item, "disable", "停用") }
                    } else { Button("启用") { change(item, "enable", "启用") } }
                    Button("卸载", role: .destructive) { change(item, "uninstall", "卸载并清空插件存储") }
                } else {
                    Button("撤销机器人", role: .destructive) {
                        ask("永久撤销“\(name)”？", ["kind": "revoke_bot", "id": item.id])
                    }
                }
            }
        }
    }

    private var reviewSummary: String {
        guard ["save_plugin", "create_bot"].contains(operation["kind"] as? String ?? "") else { return "" }
        return groups.compactMap { group in
            let chosen = options.items(group).filter { selected[group]?.contains($0.text("key")) == true }
            return chosen.isEmpty ? nil : chosen.map { $0.text("label") }.joined(separator: "、")
        }.joined(separator: "\n")
    }

    var body: some View {
        Form {
            Section {
                TextField("名称", text: $name).disabled(item != nil)
                if !plugins { LabeledContent("新令牌有效天数") { TextField("天数", text: $days).keyboardType(.numberPad).multilineTextAlignment(.trailing) } }
            }
            if let item { details(item) }
            ForEach(groups, id: \.self) { selection($0) }
            if plugins { module }
            actions
        }
        .disabled(busy)
        .overlay { if busy { ProgressView() } }
        .navigationTitle(plugins ? "插件设置" : "机器人设置")
        .onAppear(perform: setup)
        .confirmationDialog(confirmation, isPresented: Binding(get: { !confirmation.isEmpty }, set: { if !$0 { confirmation = "" } }),
                            titleVisibility: .visible) {
            Button("确认", action: submit)
            Button("取消", role: .cancel) { operation = [:] }
        } message: { Text(verbatim: reviewSummary) }
        .fileImporter(isPresented: $pick, allowedContentTypes: [.data]) { result in
            guard case .success(let url) = result else { return }
            busy = true
            file = nil
            Task {
                defer { busy = false }
                do { file = try await ModuleFile.read(url) }
                catch { model.error("无法读取文件，请选择不超过 1 MiB 的 WASM 模块。") }
            }
        }
    }
}
