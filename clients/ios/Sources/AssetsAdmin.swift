import SwiftUI
import UniformTypeIdentifiers

private let categories = ["avatar": "头像", "avatar_frame": "头像框", "title": "头衔", "badge": "徽章",
                          "chat_bubble": "聊天气泡", "profile_background": "资料卡背景", "ui_background": "界面背景"]

struct MemberGrants: View {
    @Environment(Model.self) private var model
    let user: Int64
    @State private var granted: AdminPage
    @State private var catalog = AdminPage("catalog")
    @State private var selected: Entry?
    @State private var timed = false
    @State private var expiry = Date.now.addingTimeInterval(86400 * 30)
    @State private var removing: Entry?

    init(user: Int64) {
        self.user = user
        _granted = State(initialValue: AdminPage("grants", user: user))
    }
    var body: some View {
        List {
            Section("已持有") {
                ForEach(granted.rows) { row in
                    HStack {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(row.text("name"))
                            Text(row.number("expires_at") == 0 ? "长期有效" : row.date("expires_at"))
                                .font(.footnote).foregroundStyle(.secondary)
                        }
                        Spacer()
                        if row.flag("role_bound") { Text("随组发放").font(.caption).foregroundStyle(.secondary) }
                        else { Button("回收", role: .destructive) { removing = row }.buttonStyle(.borderless) }
                    }
                }
                AdminFooter(page: granted)
            }
            Section("可发放") {
                Toggle("设置有效期", isOn: $timed)
                if timed { DatePicker("到期时间", selection: $expiry, in: Date.now...) }
                ForEach(catalog.rows) { row in
                    Button { selected = row } label: {
                        HStack {
                            Text(row.text("name"))
                            Spacer()
                            Text(categories[row.text("kind")] ?? "").foregroundStyle(.secondary)
                            Image(systemName: "gift")
                        }
                    }.disabled(granted.busy)
                }
                AdminFooter(page: catalog)
            }
        }.navigationTitle("发放与回收")
        .task { granted.load(model); catalog.load(model) }
        .confirmationDialog("向此成员发放装扮？", isPresented: Binding(
            get: { selected != nil }, set: { if !$0 { selected = nil } }
        ), titleVisibility: .visible, presenting: selected) { row in
            Button("发放 " + row.text("name")) {
                var action: Fields = ["kind": "grant", "user": user, "cosmetic_id": row.id]
                if timed { action["expires_at"] = Int64(expiry.timeIntervalSince1970) }
                granted.mutate(model, action)
            }
        }
        .confirmationDialog("回收并立即卸下装扮？", isPresented: Binding(
            get: { removing != nil }, set: { if !$0 { removing = nil } }
        ), titleVisibility: .visible, presenting: removing) { row in
            Button("回收 " + row.text("name"), role: .destructive) {
                granted.mutate(model, ["kind": "revoke_grant", "id": row.id])
            }
        }
    }
}

struct CosmeticsAdmin: View {
    @Environment(Model.self) private var model
    @State private var page = AdminPage("cosmetics")
    @State private var creating = false

    var body: some View {
        List {
            ForEach(page.rows) { row in
                NavigationLink {
                    AssetEditor(page: page, original: row)
                } label: {
                    if row.flag("active"), !row.object("asset").isEmpty {
                        Emblem(key: DecorationKey(assetId: row.number("asset_id"), revision: row.number("revision")), size: 38)
                    }
                    VStack(alignment: .leading, spacing: 3) {
                        Text(row.text("name")).font(.headline)
                        Text("\(categories[row.text("kind")] ?? "") · \(row.flag("active") ? "已上架" : "已下架") · #\(row.id)")
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                }
            }
            AdminFooter(page: page)
        }.navigationTitle("装扮库")
        .toolbar { Button("新增装扮", systemImage: "plus") { creating = true } }
        .navigationDestination(isPresented: $creating) { AssetEditor(page: page, original: nil) }
        .task { page.load(model) }.refreshable { page.load(model) }
    }
}

private struct AssetEditor: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    let page: AdminPage
    let original: Entry?
    @State private var kind = "badge"
    @State private var name = ""
    @State private var details = ""
    @State private var active = true
    @State private var order = "0"
    @State private var key = ""
    @State private var format = "webp"
    @State private var animation = ""
    @State private var animationFormat = "rive"
    @State private var width = "128"
    @State private var height = "128"
    @State private var style = "{}"
    private enum TitleMode { case text, image, overlay }
    @State private var titleMode = TitleMode.text
    private var needsImage: Bool { kind != "title" || titleMode != .text }
    @State private var render = "{}"
    @State private var confirm = false
    @State private var preview = ""
    @State private var loaded = false
    @State private var importing = false
    @State private var chooserUser: Int64?
    @State private var thumbnail: String?
    @State private var thumbnailKey = ""
    @State private var help = false

    private func fitArtwork() {
        guard kind == "chat_bubble", let w = Int(width), let h = Int(height),
              w > 0, h > 0, var options = Entry.parse(style),
              let edges = options["insets"] as? [Int] else { return }
        let fitted = SliceEditor.fitted(edges, width: w, height: h)
        options["insets"] = fitted
        options["text_box"] = BubbleGuide.centered(w, h).fields
        style = Entry(raw: ["style": options]).json("style")
    }

    private func imported(_ art: ImportedCosmetic) {
        key = art.asset.staticKey
        format = art.asset.staticFormat
        width = String(art.asset.width)
        height = String(art.asset.height)
        fitArtwork()
        animation = art.asset.animatedKey ?? ""
        animationFormat = art.asset.animatedFormat ?? "animated_webp"
        var params = Entry.parse(render) ?? [:]
        params["duration_ms"] = art.asset.render.durationMs
        params["looping"] = !animation.isEmpty
        render = Entry(raw: ["render": params]).json("render")
        preview = ""
        thumbnail = art.preview
        thumbnailKey = key
    }

    private var titleText: Binding<String> {
        Binding(get: { Entry.parse(style)?["text"] as? String ?? "" }, set: { text in
            guard var options = Entry.parse(style) else { return }
            options["text"] = text
            style = Entry(raw: ["style": options]).json("style")
        })
    }

    private func titleColor(_ background: Bool, bubble: String? = nil) -> Binding<Color> {
        let field = bubble ?? (background ? "background_color" : "color")
        return Binding(get: {
            let options = Entry.parse(style)
            let ink = Color.titleInk((options?["text_color"] as? String) ?? (options?["color"] as? String)) ?? .iris
            if let bubble { return Color.titleInk(options?[bubble] as? String) ?? (kind == "profile_background" ? Color.titleInk(options?["color"] as? String) ?? .primary : .iris) }
            return background ? (Color.titleInk(options?[field] as? String) ?? ink.titleSurface) : ink
        }, set: { color in
            var r: CGFloat = 0, g: CGFloat = 0, b: CGFloat = 0, a: CGFloat = 1
            guard var options = Entry.parse(style), UIColor(color).getRed(&r, green: &g, blue: &b, alpha: &a) else { return }
            func byte(_ x: CGFloat) -> Int { min(255, max(0, Int((x * 255).rounded()))) }
            if !background && bubble == nil { options.removeValue(forKey: "text_color") }
            let rgb = String(format: "#%02X%02X%02X", byte(r), byte(g), byte(b))
            options[field] = byte(a) == 255 ? rgb : rgb + String(format: "%02X", byte(a))
            style = Entry(raw: ["style": options]).json("style")
        })
    }

    private func profilePreview(_ path: String) -> some View {
        VStack(alignment: .leading, spacing: 9) {
            Glyphs.label(model.account?.nickname ?? "成员").font(.headline)
            Text("Lv.8  ·  win-0.2.0(19)").font(.subheadline)
        }
        .foregroundStyle(titleColor(false, bubble: "text_color").wrappedValue)
        .padding(18).frame(maxWidth: .infinity, minHeight: 152, alignment: .leading)
        .background { ThemeArtwork(path: path) }
        .clipShape(.rect(cornerRadius: 16))
    }

    @ViewBuilder private func titlePreview(_ path: String?) -> some View {
        let opacity = Entry.parse(render)?["opacity"] as? Double ?? 1
        if titleMode == .image {
            if let path, let w = Int(width), let h = Int(height), w > 0, h > 0 {
                let ratio = CGFloat(w) / CGFloat(h)
                let displayWidth = min(192, TitlePlate.maxHeight * ratio)
                ThemeArtwork(path: path, cover: false)
                    .frame(width: displayWidth, height: displayWidth / ratio).opacity(opacity)
                    .accessibilityLabel(name)
            }
        } else {
            TitleText(value: titleText.wrappedValue.isEmpty ? "头衔" : titleText.wrappedValue,
                      ink: titleColor(false).wrappedValue, surface: titleColor(true).wrappedValue,
                      limit: 192, draftPath: titleMode == .overlay ? path : nil, draftOpacity: opacity)
        }
    }

    @ViewBuilder private var titleFields: some View {
        Picker("头衔类型", selection: $titleMode) {
            Text("文字").tag(TitleMode.text)
            Text("纯图片").tag(TitleMode.image)
            Text("图片加文字").tag(TitleMode.overlay)
        }.pickerStyle(.segmented).disabled(model.files.importingArt)
        if titleMode != .image {
            TextField("头衔文字", text: titleText)
            ColorPicker("文字颜色", selection: titleColor(false), supportsOpacity: false)
            ColorPicker("背景颜色", selection: titleColor(true))
        }
        if needsImage, let original, !key.isEmpty, key == Entry(raw: original.object("asset")).text("static_key") {
            DecorationReader(key: DecorationKey(assetId: original.number("asset_id"), revision: original.number("revision"))) { skin in
                titlePreview(skin?.base.path)
            }
        } else {
            titlePreview(thumbnailKey == key ? thumbnail : nil)
        }
    }

    private func payload() -> Fields? {
        guard let sort = Int(order), var style = Entry.parse(style) else { model.error("请检查排序和样式。"); return nil }
        if kind == "title" && titleMode == .image {
            for key in ["text", "text_color", "color", "background_color", "gradient"] {
                style.removeValue(forKey: key)
            }
        }
        var body: Fields = ["kind": kind, "name": name, "description": details, "active": active,
                            "sort_order": sort, "style": style]
        guard needsImage else { return body }
        guard let w = Int(width), let h = Int(height), let render = Entry.parse(render) else {
            model.error("请检查图片尺寸和渲染参数。"); return nil
        }
        if kind == "chat_bubble" {
            if style["text_box"] != nil && BubbleGuide.read(style, width: w, height: h) == nil {
                model.error("请把字框放在原图内，或重置字框。")
                return nil
            }
            guard let edges = style["insets"] as? [Int], edges.count == 4,
                  edges.allSatisfy({ (0...8191).contains($0) }),
                  edges[0] + edges[2] < h, edges[1] + edges[3] < w else {
                model.error("九宫格中心至少要保留一个像素。")
                return nil
            }
        }
        var asset: Fields = ["width": w, "height": h, "render": render, "static_key": key, "static_format": format]
        if !animation.isEmpty { asset["animated_key"] = animation; asset["animated_format"] = animationFormat }
        body["asset"] = asset
        return body
    }
    private func save() {
        guard let body = payload() else { return }
        var action: Fields = ["kind": "cosmetic", "body": body]
        if let original { action["id"] = original.id }
        page.mutate(model, action) { dismiss() }
    }
    private func load() {
        guard let original else { return }
        kind = original.text("kind")
        name = original.text("name")
        active = original.flag("active")
        details = original.text("description")
        order = String(original.number("sort_order"))
        style = original.json("style")
        let asset = Entry(raw: original.object("asset"))
        guard !asset.raw.isEmpty else { return }
        titleMode = titleText.wrappedValue.isEmpty ? .image : .overlay
        key = asset.text("static_key")
        format = asset.text("static_format")
        animation = asset.text("animated_key")
        if !animation.isEmpty { animationFormat = asset.text("animated_format") }
        width = String(asset.number("width"))
        height = String(asset.number("height"))
        render = asset.json("render")
    }
    private func parameter(_ label: String, _ value: Binding<String>) -> some View {
        DisclosureGroup(label) {
            TextEditor(text: value).font(.footnote.monospaced()).textInputAutocapitalization(.never)
                .autocorrectionDisabled().frame(minHeight: 150)
        }
    }
    var body: some View {
        Form {
            Section {
                Picker("类型", selection: $kind) {
                    ForEach(categories.keys.sorted(), id: \.self) { Text(categories[$0] ?? "").tag($0) }
                }.disabled(original != nil)
                TextField("名称", text: $name)
                if kind == "title" { titleFields }
                TextField("说明", text: $details, axis: .vertical)
                LabeledContent("排序") { TextField("排序", text: $order).multilineTextAlignment(.trailing) }
                Toggle("上架", isOn: $active)
            }
            if needsImage {
                Section("装扮素材") {
                    if model.files.enabled {
                        HStack {
                            if let thumbnail, key == thumbnailKey {
                                ThemeArtwork(path: thumbnail, cover: false).frame(width: 46, height: 46)
                            } else if let original, original.flag("active"), !key.isEmpty, key == Entry(raw: original.object("asset")).text("static_key") {
                                Emblem(key: DecorationKey(assetId: original.number("asset_id"), revision: original.number("revision")), size: 46)
                            }
                            if model.files.importingArt {
                                ProgressView()
                                Button("取消上传") { model.files.cancel() }.buttonStyle(.borderless)
                            } else {
                                Button(key.isEmpty ? "选择图片" : "更换图片", systemImage: "photo") {
                                    chooserUser = model.account?.id
                                    importing = true
                                }.buttonStyle(.borderless).disabled(model.files.busy || page.busy)
                            }
                            Spacer()
                            Button("上传帮助", systemImage: "questionmark.circle") { help = true }
                                .labelStyle(.iconOnly).buttonStyle(.borderless)
                                .popover(isPresented: $help) {
                                    Text("可选择 PNG、JPEG 或 WebP。动态 WebP 会自动生成静态首帧。选取后将直传素材，保存装扮后才上架。")
                                        .padding().presentationCompactAdaptation(.popover)
                                }
                        }
                    }
                    if !key.isEmpty {
                        Text("\(width) × \(height) · \(animation.isEmpty ? format.uppercased() : animationFormat)")
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                    if kind == "profile_background" {
                        ColorPicker("文字颜色", selection: titleColor(false, bubble: "text_color"), supportsOpacity: false)
                        if let thumbnail, thumbnailKey == key {
                            profilePreview(thumbnail)
                        } else if let original, original.flag("active"), key == Entry(raw: original.object("asset")).text("static_key") {
                            DecorationReader(key: DecorationKey(assetId: original.number("asset_id"), revision: original.number("revision"))) { skin in
                                if let skin { profilePreview(skin.base.path) }
                            }
                        }
                    }
                    if kind == "chat_bubble", !key.isEmpty, let w = Int(width), let h = Int(height),
                       (1...8192).contains(w), (1...8192).contains(h) {
                        ColorPicker("文字颜色", selection: titleColor(false, bubble: "text_color"), supportsOpacity: false)
                        ColorPicker("链接颜色", selection: titleColor(false, bubble: "link_color"), supportsOpacity: false)
                        if let thumbnail, thumbnailKey == key {
                            SliceEditor(path: thumbnail, width: w, height: h, style: $style, opacity: Entry.parse(render)?["opacity"] as? Double ?? 1)
                        } else if let original, original.flag("active"), key == Entry(raw: original.object("asset")).text("static_key") {
                            DecorationReader(key: DecorationKey(assetId: original.number("asset_id"), revision: original.number("revision"))) { skin in
                                if let skin { SliceEditor(path: skin.base.path, width: w, height: h, style: $style, opacity: Entry.parse(render)?["opacity"] as? Double ?? 1) }
                            }
                        }
                    }
                    DisclosureGroup("手动配置") {
                        TextField("对象路径", text: $key).autocorrectionDisabled().textInputAutocapitalization(.never)
                        Picker("格式", selection: $format) {
                            ForEach(["webp", "avif", "png", "jpeg"], id: \.self) { Text($0).tag($0) }
                        }
                        HStack {
                            Text("像素")
                            TextField("宽", text: $width).multilineTextAlignment(.trailing)
                            Text("×")
                            TextField("高", text: $height).multilineTextAlignment(.trailing)
                        }.keyboardType(.numberPad)
                        TextField("对象路径（可选）", text: $animation).autocorrectionDisabled().textInputAutocapitalization(.never)
                        if !animation.isEmpty {
                            Picker("格式", selection: $animationFormat) {
                                ForEach(["rive", "dotlottie", "animated_webp", "animated_avif", "hevc_alpha", "webm_alpha"], id: \.self) {
                                    Text($0).tag($0)
                                }
                            }
                        }
                    }
                }
            }
            Section {
                parameter("样式 · JSON", $style)
                if needsImage { parameter("渲染参数 · JSON", $render) }
                Button("预览元数据") {
                    if let data = payload() { preview = Entry(raw: ["data": data]).json("data") }
                }
                if !preview.isEmpty { Text(preview).font(.caption.monospaced()).textSelection(.enabled) }
            }
        }
        .navigationTitle(original == nil ? "新建装扮" : "编辑装扮")
        .onAppear { if !loaded { load(); loaded = true } }
        .onDisappear { if model.files.importingArt { model.files.cancel() } }
        .fileImporter(isPresented: $importing, allowedContentTypes: [.png, .jpeg, .webP]) { result in
            guard case .success(let url) = result, chooserUser == model.account?.id else { return }
            model.files.importArt(url, apply: imported)
        }
        .onChange(of: style) { preview = "" }
        .onChange(of: titleMode) { preview = "" }
        .onChange(of: kind) { _, next in
            guard original == nil else { return }
            if next == "title" {
                titleMode = key.isEmpty ? .text : .image
                style = ##"{"text":"","color":"#394CC2"}"##
            }
            else if next == "chat_bubble" {
                style = ##"{"text_color":"#1E2233","link_color":"#394CC2","insets":[12,12,12,12],"padding":[8,12,8,12]}"##
                fitArtwork()
            } else { style = "{}" }
        }
        .toolbar {
            Button("保存") {
                if original?.flag("active") == true && !active { confirm = true } else { save() }
            }.disabled(page.busy || model.files.importingArt || (needsImage && key.isEmpty) || name.isEmpty ||
                       (kind == "title" && titleMode != .image && titleText.wrappedValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty))
        }
        .confirmationDialog("下架会让所有成员立即卸下此装扮。", isPresented: $confirm, titleVisibility: .visible) {
            Button("下架", role: .destructive) { save() }
        }
    }
}

private let purposes = ["avatar": "头像", "image": "图片", "video": "视频", "cosmetic": "装扮",
                        "icon": "图标", "theme": "主题", "release": "安装包", "patch": "补丁"]
private let mediaStates = ["pending": "待上传", "publishing": "确认中", "confirmed": "已发布",
                           "expired": "已过期", "removed": "已撤下"]

struct StorageAdmin: View {
    @Environment(Model.self) private var model
    @State private var page = AdminPage("media")
    @State private var selected: Entry?
    private func size(_ bytes: Int64) -> String {
        ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)
    }
    var body: some View {
        List {
            if let totals = page.totals {
                Section("用量") {
                    if let limit = totals.raw["user_quota_bytes"] as? NSNumber {
                        LabeledContent("每人配额", value: limit.int64Value == 0 ? "不限" : size(limit.int64Value))
                        if totals.number("total_quota_bytes") > 0 {
                            LabeledContent("全站配额", value: size(totals.number("total_quota_bytes")))
                        }
                    } else { Label("未启用直传", systemImage: "icloud.slash") }
                    LabeledContent("已确认", value: size(totals.number("used_bytes")))
                    LabeledContent("预留", value: size(totals.number("reserved_bytes")))
                    LabeledContent("等待清理", value: String(totals.number("awaiting_cleanup")))
                }
            }
            Section("上传记录") {
                ForEach(page.rows) { row in
                    HStack {
                        VStack(alignment: .leading, spacing: 4) {
                            let title = purposes[row.text("purpose")] ?? row.text("purpose")
                            let state = mediaStates[row.text("state")] ?? row.text("state")
                            Text("#\(row.id) · \(title) · \(size(row.number("bytes")))")
                            Text("成员 \(row.number("owner")) · \(state)").font(.caption).foregroundStyle(.secondary)
                        }
                        Spacer()
                        if row.text("state") == "confirmed" {
                            Button("移除", role: .destructive) { selected = row }.buttonStyle(.borderless)
                        }
                    }
                }
                AdminFooter(page: page)
            }
        }
        .navigationTitle("媒体存储")
        .searchable(text: $page.search, prompt: "按成员 ID 筛选")
        .task(id: page.search) {
            if !page.search.isEmpty { try? await Task.sleep(for: .milliseconds(300)) }
            if !Task.isCancelled { page.load(model) }
        }
        .refreshable { page.load(model) }
        .confirmationDialog("移除媒体及其消息引用？", isPresented: Binding(
            get: { selected != nil }, set: { if !$0 { selected = nil } }
        ), titleVisibility: .visible, presenting: selected) { row in
            Button("确认移除 #\(row.id)", role: .destructive) {
                page.mutate(model, ["kind": "remove_media", "id": row.id])
            }
        }
    }
}
