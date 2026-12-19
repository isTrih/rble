import SwiftUI

// This screen announces signed desktop and Android packages. It never
// downloads an installer or changes iOS distribution through TestFlight.
struct ReleaseAdmin: View {
    @Environment(Model.self) private var model
    @State private var channel = "preview"
    @State private var catalog: Entry?
    @State private var preview: Entry?
    @State private var busy = false
    @State private var confirming = false

    private var active: Entry? {
        preview ?? catalog?.items("items").first { $0.object("manifest")["channel"] as? String == channel }
    }

    private func send(_ action: Fields, checking: Bool = false) {
        guard !busy, model.account?.has(15) == true else { return }
        busy = true
        preview = nil
        model.admin.request(action) { response in
            busy = false
            guard let response, model.account?.has(15) == true else { return }
            if checking {
                guard (response["manifest"] as? Fields)?["channel"] as? String == channel else { return }
                preview = Entry(raw: response)
            } else {
                catalog = Entry(raw: response)
            }
        }
    }

    var body: some View {
        List {
            Section {
                Picker("更新通道", selection: $channel) {
                    Text("预览版").tag("preview")
                    Text("测试版").tag("beta")
                    Text("正式版").tag("stable")
                }
                .pickerStyle(.segmented)
                .onChange(of: channel) { preview = nil }
                Button("核验并预览") { send(["kind": "preview_release", "channel": channel], checking: true) }
                if busy {
                    ProgressView()
                } else if let preview {
                    if preview.flag("changed") {
                        Button("通知检查更新") { confirming = true }
                    } else {
                        Text("已通知当前版本").foregroundStyle(.secondary)
                    }
                } else if let active {
                    LabeledContent("上次通知", value: "#\(active.number("revision")) · \(active.date("published_at"))")
                } else if catalog != nil {
                    Text("本社区还没有通知过这个通道。").foregroundStyle(.secondary)
                }
            }
            .disabled(busy)

            if let active {
                let manifest = Entry(raw: active.object("manifest"))
                Section("签名清单") {
                    LabeledContent("签发", value: manifest.date("issued"))
                    LabeledContent("到期", value: manifest.date("expires"))
                    DisclosureGroup("Ed25519 与 SHA-256") {
                        Text(active.text("signature")).font(.caption.monospaced())
                        Text(active.text("digest")).font(.caption.monospaced())
                    }
                }
                ForEach(Array(manifest.items("packages").enumerated()), id: \.offset) { _, package in
                    PackageDetails(package: package)
                }
            }

            if let catalog {
                Section("通知记录") {
                    ForEach(Array(catalog.items("history").enumerated()), id: \.offset) { _, row in
                        LabeledContent("#\(row.number("revision")) · \(row.text("channel"))", value: row.date("published_at"))
                    }
                }
            }
        }
        .navigationTitle("版本分发")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar { Button("刷新", systemImage: "arrow.clockwise") { send(["kind": "releases"]) }.disabled(busy) }
        .onAppear { if catalog == nil { send(["kind": "releases"]) } }
        .confirmationDialog("通知成员检查更新？", isPresented: $confirming, titleVisibility: .visible) {
            Button("通知检查更新") {
                guard let preview, preview.flag("changed") else { return }
                send(["kind": "announce_release", "channel": channel, "digest": preview.text("digest"),
                      "expected_revision": preview.number("expected_revision")])
            }
        } message: {
            Text("客户端会独立校验该通道，通话不会中断。")
        }
    }
}

private struct PackageDetails: View {
    let package: Entry

    private func artifact(_ row: Entry) -> some View {
        DisclosureGroup(row.number("size").formatted(.byteCount(style: .file))) {
            Text(row.text("file")).font(.footnote)
            Text(row.text("sha256")).font(.caption.monospaced())
        }
    }

    var body: some View {
        let policy = Entry(raw: package.object("policy"))
        Section(package.text("platform")) {
            LabeledContent("版本", value: "\(package.text("version")) (\(package.number("build")))")
            LabeledContent("最低构建", value: String(policy.number("minimum_build")))
            LabeledContent("图标库", value: String(policy.number("icon_pack_version")))
            LabeledContent("生效时间", value: policy.date("starts_at"))
            LabeledContent("灰度", value: (Double(policy.number("rollout_bps")) / 10000)
                .formatted(.percent.precision(.fractionLength(0...2))))
            LabeledContent { artifact(Entry(raw: package.object("full"))) } label: { Text("完整包") }
            ForEach(Array(package.items("deltas").enumerated()), id: \.offset) { _, delta in
                LabeledContent { artifact(Entry(raw: delta.object("patch"))) } label: {
                    Text("从 #\(delta.number("from_build")) 升级")
                }
            }
        }
    }
}
