import SwiftUI

private enum Mode: String {
    case login = "登录"
    case join = "邀请注册"
    case reset = "重置密码"

    var title: String {
        switch self {
        case .login: "欢迎回来"
        case .join: "加入社区"
        case .reset: "设置新密码"
        }
    }
}

struct SignIn: View {
    @Bindable var model: Model
    @State private var mode = Mode.login
    @State private var username = ""
    @State private var password = ""
    @State private var code = ""
    @State private var remember = true
    @FocusState private var focus: String?

    private var valid: Bool {
        !password.isEmpty && (mode == .reset || !username.isEmpty) &&
        (mode == .login || !code.isEmpty) && !model.busy
    }
    private func choose(_ next: Mode) {
        mode = next
        password = ""
        code = ""
        model.message = ""
        focus = mode == .reset ? "code" : "username"
    }
    private func submit() {
        guard valid else { return }
        var credentials: [String: Any] = ["host": model.host, "password": password]
        model.message = ""
        if mode == .reset {
            credentials["code"] = code
            if model.send("reset", credentials) { choose(.login) }
        } else {
            credentials["username"] = username
            credentials["remember"] = remember
            if mode == .join { credentials["invite"] = code }
            if model.send("login", credentials) { password = ""; code = "" }
        }
    }

    private func field<Content: View>(_ name: String, _ symbol: String,
                                      @ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 7) {
            Text(name).font(.system(size: 13, weight: .medium))
            HStack(spacing: 10) {
                Image(systemName: symbol).frame(width: 17).foregroundStyle(.secondary)
                content().textFieldStyle(.plain).font(.system(size: 14)).onSubmit(submit)
            }
            .padding(.horizontal, 13).frame(height: 40)
            .background(.quaternary.opacity(0.55), in: .rect(cornerRadius: 10))
        }
    }

    var body: some View {
        GeometryReader { size in
            HStack(spacing: 0) {
                Soundscape().frame(width: min(size.size.width * 0.425, size.size.height * 0.87))
                ScrollView {
                    VStack(alignment: .leading, spacing: 17) {
                        HStack(alignment: .center) {
                            Text(mode.title).font(.system(size: 27, weight: .bold))
                            Spacer()
                            if mode != .reset {
                                Picker("方式", selection: Binding(get: { mode }, set: { value in choose(value) })) {
                                    Text("登录").tag(Mode.login)
                                    Text("注册").tag(Mode.join)
                                }
                                .pickerStyle(.segmented).labelsHidden().frame(width: 116).controlSize(.large)
                            }
                        }.padding(.bottom, 7)
                        Banner(model: model)
                        field("服务器", "server.rack") {
                            TextField("chat.trih.top", text: $model.host).focused($focus, equals: "host")
                                .accessibilityLabel("服务器域名或 IP")
                                .help("支持域名、IPv4 或 IPv6。账号和语音端口已固定。")
                        }
                        if mode != .reset {
                            field("账号", "person") {
                                TextField(mode == .join ? "3–32 个字符" : "输入账号", text: $username)
                                    .textContentType(.username).focused($focus, equals: "username")
                            }
                        }
                        if mode != .login {
                            field(mode == .join ? "邀请码" : "一次性重置码", "ticket") {
                                SecureField("由管理员提供", text: $code).focused($focus, equals: "code")
                            }
                        }
                        field(mode == .reset ? "新密码" : "密码", "lock") {
                            SecureField(mode == .login ? "输入密码" : "12–128 个字符", text: $password)
                                .textContentType(mode == .login ? .password : .newPassword)
                                .focused($focus, equals: "password")
                        }
                        HStack {
                            if mode != .reset {
                                Toggle("保持登录", isOn: $remember).toggleStyle(.checkbox)
                                    .help("仅将此服务器的会话保存到 macOS 钥匙串")
                            }
                            Spacer()
                            if mode == .login {
                                Button("忘记密码") { choose(.reset) }.buttonStyle(.link)
                            } else if mode == .reset {
                                Button("返回登录") { choose(.login) }.buttonStyle(.link)
                            }
                        }
                        Button(action: submit) {
                            HStack {
                                if model.busy { ProgressView().controlSize(.small) }
                                else { Text(mode == .join ? "注册并登录" : mode.rawValue).fontWeight(.semibold) }
                            }
                            .frame(maxWidth: .infinity).frame(height: 32)
                        }
                        .buttonStyle(.borderedProminent).controlSize(.large)
                        .keyboardShortcut(.defaultAction).disabled(!valid)
                        if model.resumable && mode == .login {
                            Button("恢复已保存的会话") { model.send("resume", ["host": model.host]) }
                                .buttonStyle(.link).frame(maxWidth: .infinity)
                        }
                    }
                    .disabled(model.busy)
                    .frame(maxWidth: 348)
                    .padding(.horizontal, 30).padding(.vertical, 40)
                    .frame(maxWidth: .infinity, minHeight: size.size.height)
                }.scrollBounceBehavior(.basedOnSize)
            }
        }
        .background(Color(nsColor: .textBackgroundColor))
        .onDisappear { password = ""; code = "" }
    }
}
