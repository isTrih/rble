import SwiftUI

struct SignInView: View {
    @Environment(Model.self) private var model
    private enum Mode: String { case login = "登录", register = "注册", reset = "重置密码" }
    @State private var mode = Mode.login
    @State private var username = ""
    @State private var password = ""
    @State private var code = ""
    @State private var remember = true
    @State private var about = false
    @State private var server = false
    @FocusState private var focus: Field?
    private enum Field { case username, code, password, server }

    private var ready: Bool {
        !model.busy && !model.host.isEmpty && !password.isEmpty &&
        (mode == .reset || !username.isEmpty) && (mode == .login || !code.isEmpty)
    }

    var body: some View {
        @Bindable var state = model
        @Bindable var checks = model.checks
        NavigationStack {
            ScrollView {
                VStack(spacing: 22) {
                    VStack(spacing: 5) {
                        Bird(size: 148)
                        Text("Rble").font(.system(size: 38, weight: .heavy, design: .rounded))
                        Button {
                            server.toggle()
                            focus = server ? .server : nil
                        } label: {
                            HStack(spacing: 5) {
                                Text(model.host.isEmpty ? "服务器" : model.host)
                                Image(systemName: "chevron.down").font(.caption2.bold())
                            }.font(.subheadline)
                        }.accessibilityLabel("切换服务器")
                    }.padding(.bottom, 7)
                    VStack(spacing: 0) {
                        if server {
                            field("network") {
                                TextField("服务器域名或 IP", text: $state.host)
                                    .keyboardType(.URL).focused($focus, equals: .server)
                                    .onSubmit { focus = .username }
                            }
                            Divider().padding(.leading, 52)
                        }
                        if mode != .reset {
                            field("person") {
                                TextField("账号", text: $username)
                                    .textContentType(.username).focused($focus, equals: .username)
                                    .onSubmit { focus = mode == .login ? .password : .code }
                            }
                            Divider().padding(.leading, 52)
                        }
                        if mode != .login {
                            field("key") {
                                SecureField(mode == .register ? "邀请码" : "一次性重置码", text: $code)
                                    .privacySensitive().focused($focus, equals: .code).onSubmit { focus = .password }
                            }
                            Divider().padding(.leading, 52)
                        }
                        field("lock") {
                            SecureField(mode == .login ? "密码" : "新密码，8–128 个字符", text: $password)
                                .textContentType(mode == .login ? .password : .newPassword)
                                .focused($focus, equals: .password).privacySensitive()
                                .submitLabel(.go).onSubmit { submit() }
                        }
                    }
                    .autocorrectionDisabled().textInputAutocapitalization(.never)
                    .background(Color(uiColor: .secondarySystemGroupedBackground), in: .rect(cornerRadius: 22))
                    if mode != .reset {
                        HStack {
                            Toggle("保持登录", isOn: $remember).toggleStyle(.button)
                                .labelStyle(.titleOnly).buttonStyle(.borderless)
                                .accessibilityValue(remember ? "已选中" : "未选中")
                                .overlay(alignment: .leading) {
                                    Image(systemName: remember ? "checkmark.circle.fill" : "circle")
                                        .offset(x: -24).foregroundStyle(remember ? Color.iris : .secondary)
                                        .allowsHitTesting(false)
                                }.padding(.leading, 26)
                            Spacer()
                            if mode == .login { Button("忘记密码") { choose(.reset) } }
                        }.font(.subheadline).padding(.horizontal, 4)
                    } else {
                        Text("请私下向服务器管理员领取重置码，15 分钟内有效。")
                            .font(.footnote).foregroundStyle(.secondary)
                            .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 4)
                    }
                    Button(action: submit) {
                        Group {
                            if model.busy { ProgressView().tint(.white) }
                            else { Text(mode == .register ? "注册并登录" : mode.rawValue).fontWeight(.semibold) }
                        }.frame(maxWidth: .infinity, minHeight: 38)
                    }
                    .rbleButtonStyle(prominent: true).controlSize(.large).disabled(!ready)
                    if model.resumable && mode == .login {
                        Button("恢复已保存的会话") { model.send("resume", ["host": model.host]) }
                            .disabled(model.busy)
                    }
                    Button(mode == .login ? "注册账号" : "返回登录") {
                        choose(mode == .login ? .register : .login)
                    }.disabled(model.busy)
                }
                .frame(maxWidth: 400)
                .padding(.horizontal, 26)
                .padding(.vertical, 16)
                .frame(maxWidth: .infinity)
            }
            .scrollBounceBehavior(.basedOnSize)
            .scrollDismissesKeyboard(.interactively)
            .onChange(of: model.resetRevision) {
                if mode == .reset {
                    password = ""
                    code = ""
                    mode = .login
                    focus = .username
                }
            }
            .background {
                LinearGradient(colors: [.iris.opacity(0.16), Color(uiColor: .systemGroupedBackground)],
                               startPoint: .top, endPoint: .center).ignoresSafeArea()
            }
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button("连接与声音", systemImage: "headphones") {
                        focus = nil
                        checks.open()
                    }.disabled(model.busy)
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button("关于", systemImage: "info.circle") { about = true }
                }
            }
            .sheet(isPresented: $checks.presented, onDismiss: { checks.stop() }) { DeviceCheckView() }
            .sheet(isPresented: $about) { About().withNotices() }
        }
    }

    private func field(_ symbol: String, @ViewBuilder content: () -> some View) -> some View {
        HStack(spacing: 12) {
            Image(systemName: symbol).foregroundStyle(.secondary).frame(width: 23)
            content()
        }.padding(.horizontal, 17).frame(minHeight: 58)
    }

    private func choose(_ target: Mode) {
        password = ""
        code = ""
        focus = nil
        model.clearMessage()
        mode = target
    }

    private func submit() {
        guard ready else { return }
        focus = nil
        model.clearMessage()
        if mode == .reset {
            model.send("reset", ["host": model.host, "code": code, "password": password])
        } else {
            var body: [String: Any] = ["host": model.host, "username": username, "password": password,
                                       "remember": remember]
            if mode == .register { body["invite"] = code }
            model.send("login", body)
        }
        password = ""
        code = ""
    }
}
