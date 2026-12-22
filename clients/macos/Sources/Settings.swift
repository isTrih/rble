import SwiftUI

private func timeLabel(_ seconds: Int64) -> String {
    Date(timeIntervalSince1970: Double(seconds)).formatted(date: .abbreviated, time: .shortened)
}

struct SettingsPanel: View {
    let model: Model
    let account: Account
    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            HStack {
                Text(model.panel.rawValue).font(.title.bold())
                Spacer()
                Button {
                    model.navigate(model.panel, userId: model.historyTarget)
                } label: { Image(systemName: "arrow.clockwise") }.help("刷新")
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    switch model.panel {
                    case .voice: EmptyView()
                    case .profile: ProfileEditor(model: model, account: account)
                    case .devices: DevicesView(model: model)
                    case .cosmetics: Wardrobe(model: model)
                    case .audio: AudioPanel(model: model)
                    case .history: HistoryPanel(model: model, account: account)
                    }
                }.padding(2).frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }
}

private struct ProfileEditor: View {
    let model: Model
    let account: Account
    @State private var nickname = ""
    @State private var bio = ""
    var body: some View {
        HStack(spacing: 16) {
            Avatar(name: nickname, size: 64)
            VStack(alignment: .leading, spacing: 6) {
                EmojiText(nickname, size: 23).font(.title2.bold()).lineLimit(1)
                Text("@\(account.username)  ·  Lv.\(account.level)  ·  \(account.xp) XP").foregroundStyle(.secondary)
            }
        }.padding(.bottom, 8).onAppear { nickname = account.nickname; bio = account.bio }
        Text("昵称").font(.headline)
        TextField("昵称", text: $nickname).textFieldStyle(.roundedBorder).controlSize(.large)
        Text("个人简介").font(.headline)
        TextField("写一句自我介绍", text: $bio, axis: .vertical)
            .textFieldStyle(.roundedBorder).controlSize(.large).lineLimit(3...6)
        if !bio.isEmpty { EmojiText(bio).foregroundStyle(.secondary).lineLimit(5) }
        HStack {
            Text("\(bio.count) / 512").font(.caption).foregroundStyle(.secondary)
            Spacer()
            Button("保存资料") { model.send("profile", ["nickname": nickname, "bio": bio]) }
                .buttonStyle(.borderedProminent).disabled(nickname.isEmpty || nickname.count > 48 || bio.count > 512)
        }
    }
}
private struct DevicesView: View {
    let model: Model
    @State private var removing: LoginDevice?
    var body: some View {
        Text("移除设备会立即撤销它的登录会话，并断开相关语音连接。").foregroundStyle(.secondary)
        ForEach(model.sessions) { device in
            HStack(spacing: 14) {
                Image(systemName: ["android","ios"].contains(device.platform) ? "iphone" : "desktopcomputer")
                    .font(.title2).foregroundStyle(Color.iris)
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Text(device.platform).font(.headline)
                        if device.current { Text("当前设备").foregroundStyle(Color.leaf).font(.caption.bold()) }
                    }
                    Text("版本 \(device.appVersion)  ·  图标库 \(device.iconPackVersion)").foregroundStyle(.secondary)
                    Text("登录于 \(timeLabel(device.createdAt))").font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                if !device.current { Button("移除", role: .destructive) { removing = device } }
            }.padding(16).background(.quaternary.opacity(0.5), in: .rect(cornerRadius: 14))
        }
        .confirmationDialog("移除此设备？", isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
                            titleVisibility: .visible, presenting: removing) { device in
            Button("移除并下线", role: .destructive) { model.send("revoke", ["id": device.id]) }
        }
    }
}

private struct HistoryPanel: View {
    let model: Model
    let account: Account
    @State private var revealed = false
    private let names = ["register": "注册", "login": "登录", "voice": "语音", "ws": "事件连接"]
    var body: some View {
        HStack {
            if let id = model.historyTarget, id != account.id {
                Text("成员 \(String(id)) · 管理员访问会记录到审计日志").foregroundStyle(.secondary)
            } else { Text("本账号最近 20 次连接").foregroundStyle(.secondary) }
            Spacer()
            Button(revealed ? "隐藏 IP" : "显示 IP", systemImage: revealed ? "eye.slash" : "eye") { revealed.toggle() }
        }
        ForEach(model.accesses) { item in
            VStack(alignment: .leading, spacing: 7) {
                HStack {
                    Text(names[item.source] ?? item.source).font(.headline)
                    Spacer()
                    Text(timeLabel(item.at)).font(.callout).foregroundStyle(.secondary)
                }
                if revealed { Text(item.ip).font(.body.monospaced()).textSelection(.enabled).privacySensitive() }
                else { Text("••••••••").foregroundStyle(.secondary).accessibilityLabel("IP 已隐藏") }
                if let region = item.region {
                    Text(region).foregroundStyle(.secondary).lineLimit(2)
                }
            }.padding(15).background(.quaternary.opacity(0.45), in: .rect(cornerRadius: 14))
        }
        Link("IP地址位置数据由纯真CZ88提供支持", destination: URL(string: "https://www.cz88.net")!)
            .font(.caption)
    }
}
private struct Wardrobe: View {
    let model: Model
    var body: some View {
        if model.inventory.isEmpty {
            ContentUnavailableView("暂时没有装扮", systemImage: "tshirt",
                                   description: Text("管理员发放的装扮会出现在这里。"))
        } else {
            let selected = model.equipped.compactMap { id in model.inventory.first { $0.id == id } }
            let rest = model.inventory.filter { !model.equipped.contains($0.id) }
            if !selected.isEmpty {
                Text("正在佩戴").font(.headline)
                ForEach(selected) { row($0, wearing: true) }
            }
            if !rest.isEmpty {
                Text("我的收藏").font(.headline)
                ForEach(rest) { row($0, wearing: false) }
            }
        }
    }
    private func row(_ item: Grant, wearing: Bool) -> some View {
        HStack(spacing: 12) {
            Image(systemName: item.kind == "badge" ? "medal" : "sparkles").foregroundStyle(Color.iris)
            VStack(alignment: .leading, spacing: 5) {
                EmojiText(item.name).font(.headline)
                Text(item.category + (item.expiresAt.map { "  ·  " + timeLabel($0) + " 到期" } ?? ""))
                    .font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
            if wearing && item.kind == "badge" {
                Button { model.moveBadge(item.id, direction: -1) } label: { Image(systemName: "arrow.up") }.help("上移")
                Button { model.moveBadge(item.id, direction: 1) } label: { Image(systemName: "arrow.down") }.help("下移")
            }
            Button(wearing ? "取下" : "佩戴") { model.wear(item) }
        }.padding(14).background(.quaternary.opacity(0.5), in: .rect(cornerRadius: 14))
    }
}

private struct AudioPanel: View {
    @Bindable var model: Model
    @State private var license = false
    private func device(_ title: String, selection: Binding<String>, names: [String]) -> some View {
        Picker(title, selection: selection) {
            Text("系统默认").tag("")
            ForEach(names, id: \.self) { name in Text(name).tag(name) }
            if !selection.wrappedValue.isEmpty && !names.contains(selection.wrappedValue) {
                Text("设备已断开").tag(selection.wrappedValue)
            }
        }.onChange(of: selection.wrappedValue) { model.configure() }
    }
    var body: some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 18) {
                device("麦克风", selection: $model.input, names: model.hardware.inputs)
                device("扬声器", selection: $model.output, names: model.hardware.outputs)
                Toggle("按住说话", isOn: $model.ptt).onChange(of: model.ptt) { model.configure() }
                Text("开启后，在语音页面按住空格键或底部按钮发言。关闭后自动检测声音。")
                    .foregroundStyle(.secondary).font(.callout)
                Toggle("仅使用 TLS 隧道", isOn: $model.tunnel)
                    .onChange(of: model.tunnel) { model.send("tunnel", ["enabled": model.tunnel]) }
            }.padding(12).frame(maxWidth: .infinity, alignment: .leading)
        }
        GroupBox {
            VStack(alignment: .leading, spacing: 9) {
                Toggle("游戏模式", isOn: $model.game)
                Text("使用静态装扮，语音指示仅在说话状态改变时更新。").foregroundStyle(.secondary).font(.callout)
            }.padding(12).frame(maxWidth: .infinity, alignment: .leading)
        }
        Text("彩色表情").font(.headline)
        EmojiText("🐣  🥰  🎧  🇨🇳  👋🏽  👩‍💻  👨‍👩‍👧‍👦  ❤️", size: 27)
        HStack {
            Link("Toss Face · Toss Team", destination: URL(string: "https://toss.im/tossface/copyright")!)
            Button("许可与署名") { license = true }.buttonStyle(.link)
        }.font(.caption).sheet(isPresented: $license) {
            VStack(alignment: .leading) {
                Text("Toss Face").font(.title2.bold())
                Text("All emojis designed by Toss Face · Toss Team")
                ScrollView {
                    if let path = Bundle.main.url(forResource: "TossFace-License", withExtension: "txt"),
                       let text = try? String(contentsOf: path, encoding: .utf8) {
                        Text(text).font(.callout).textSelection(.enabled)
                    }
                }
                Button("完成") { license = false }.keyboardShortcut(.defaultAction)
            }.padding(22).frame(width: 560, height: 480)
        }
    }
}
