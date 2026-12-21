import AVFAudio
import Observation
import SwiftUI

struct ConnectionReport: Decodable {
    struct Reading: Decodable {
        let ok: Bool
        let text: String
    }
    let request: UInt32
    let accounts, voice: Reading
    let udp: Reading?
}

struct SoundProgress: Decodable {
    enum Phase: String, Decodable {
        case recording, playing, complete, quiet, timeout
        case inputError = "input_error", outputError = "output_error", codecError = "codec_error"
    }
    let phase: Phase
    let progress, level: Int
}

/// Separate from the active call. A late permission, network or driver
/// callback cannot reopen a dismissed sheet or start a new recording.
@Observable final class DeviceCheck {
    enum Mode { case idle, network, permission, sound }
    var presented = false
    var denoise = true
    private(set) var mode = Mode.idle
    private(set) var report: ConnectionReport?
    private(set) var sample: SoundProgress?
    private(set) var status = ""
    private(set) var warning = false
    @ObservationIgnored private(set) var request: UInt32 = 0
    @ObservationIgnored private unowned let model: Model
    @ObservationIgnored private let hardware: AudioSession

    init(_ model: Model, hardware: AudioSession) {
        self.model = model
        self.hardware = hardware
    }

    var listening: Bool { mode == .permission || mode == .sound }
    private var allowed: Bool {
        presented && !model.protected && model.account == nil && !model.connected && !model.busy
    }

    func open() {
        guard !presented, mode == .idle, model.account == nil, !model.busy else { return }
        status = ""
        warning = false
        report = nil
        sample = nil
        presented = true
    }

    func network() {
        guard allowed, mode == .idle else { return }
        request &+= 1
        mode = .network
        if !model.send("check_connection", ["request": request, "host": model.host]) {
            finish("无法开始检测，请重试", warning: true)
        }
    }

    func record() {
        guard allowed, mode == .idle else { return }
        request &+= 1
        let id = request
        mode = .permission
        warning = false
        sample = nil
        status = "正在请求麦克风权限…"
        model.microphone.request { [self] granted in
            guard id == request, mode == .permission else { return }
            guard granted else { finish("请在系统设置中允许使用麦克风", warning: true); return }
            guard allowed else { finish("已停止，轻点可重新试音"); return }
            mode = .sound
            status = "正在打开麦克风…"
            hardware.activate(recording: true) { [self] ready in
                guard id == request, mode == .sound else { return }
                guard ready && allowed else { finish("音频设备不可用，请重试", warning: true); return }
                if !model.send("check_sound", ["request": id, "denoise": denoise]) {
                    finish("无法开始试音，请重试", warning: true)
                }
            }
        }
    }

    func receive(_ result: ConnectionReport) {
        guard presented, mode == .network, request == result.request else { return }
        report = result
        mode = .idle
    }

    func receive(_ id: UInt32, _ state: SoundProgress) {
        guard presented, mode == .sound, request == id else { return }
        switch state.phase {
        case .recording, .playing:
            sample = state
            status = state.phase == .recording ? "正在录音" : "正在回放"
        case .complete: finish("回放完成")
        case .quiet: finish("输入声音较轻，请靠近麦克风重试", warning: true)
        case .timeout: finish("设备响应超时，请重试", warning: true)
        case .inputError: finish("请检查麦克风和系统权限", warning: true)
        case .outputError: finish("请检查扬声器或耳机", warning: true)
        case .codecError: finish("音频处理失败，请重试", warning: true)
        }
    }

    func stop(_ text: String = "已停止") {
        guard mode != .idle else { return }
        if mode == .permission { model.microphone.cancel() }
        request &+= 1
        model.send("cancel_check")
        if listening { finish(text) }
        else { mode = .idle }
    }

    private func finish(_ text: String, warning: Bool = false) {
        if mode == .sound { hardware.stop() }
        mode = .idle
        sample = nil
        status = text
        self.warning = warning
    }
}

struct DeviceCheckView: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var help = false

    var body: some View {
        @Bindable var test = model.checks
        NavigationStack {
            List {
                Section {
                    HStack {
                        Image(systemName: "server.rack").foregroundStyle(.secondary)
                        Text(model.host.isEmpty ? "chat.trih.top" : model.host)
                            .font(.headline).lineLimit(1).truncationMode(.middle)
                        Spacer()
                        if test.mode == .network { ProgressView() }
                    }
                    reading("账号服务", icon: "checkmark.shield", test.report?.accounts)
                    reading("语音握手", icon: "lock", test.report?.voice)
                    reading("UDP 往返", icon: "antenna.radiowaves.left.and.right", test.report?.udp)
                    Button(test.mode == .network ? "取消" : test.report == nil ? "检测连接" : "重新检测") {
                        if test.mode == .network { test.stop() }
                        else { test.network() }
                    }.disabled(test.listening)
                }
                Section {
                    if model.microphone.denied {
                        Button("前往设置允许使用麦克风", systemImage: "gear") { model.microphone.settings() }
                    }
                    Toggle("降噪", isOn: $test.denoise)
                        .disabled(test.listening)
                    VStack(alignment: .leading, spacing: 14) {
                        let playing = test.sample?.phase == .playing
                        Label(test.status.isEmpty ? "试着说一句话" : test.status,
                              systemImage: playing ? "speaker.wave.2" : "mic")
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(test.warning ? Color.red : .primary)
                        HStack(spacing: 3) {
                            ForEach(0..<26, id: \.self) { index in
                                let filled = index * 100 < (test.sample?.level ?? 0) * 26
                                RoundedRectangle(cornerRadius: 3)
                                    .fill(filled ? (playing ? Color.leaf : .iris) : Color.secondary.opacity(0.17))
                            }
                        }.frame(height: 25).accessibilityHidden(true)
                        ProgressView(value: Double(test.sample?.progress ?? 0), total: 100)
                            .tint(playing ? Color.leaf : .iris)
                            .accessibilityLabel(playing ? "回放进度" : "录音进度")
                    }.padding(.vertical, 10)
                } header: {
                    Text("本地试音")
                } footer: {
                    Text("录音仅用于本次回放，不会上传。")
                }
            }
            .safeAreaInset(edge: .bottom) {
                Button {
                    if test.listening { test.stop() }
                    else { test.record() }
                } label: {
                    Label(test.listening ? "停止" : "录 3 秒并回放", systemImage: test.listening ? "stop.fill" : "waveform")
                        .font(.headline)
                        .frame(maxWidth: .infinity, minHeight: 36)
                }
                .rbleButtonStyle(prominent: true).controlSize(.large)
                .tint(test.listening ? Color.red : .iris)
                .disabled(test.mode == .network)
                .padding(.horizontal, 22).padding(.bottom, 12)
            }
            .navigationTitle("连接与声音").navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("关闭", systemImage: "xmark") { test.stop(); dismiss() }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button("检测说明", systemImage: "questionmark.circle") { help = true }
                }
            }
            .alert("连接检测", isPresented: $help) {
                Button("知道了", role: .cancel) {}
            } message: {
                Text("账号和语音分别检查 HTTPS 就绪状态和 TLS 协议握手。UDP 只测一次状态包往返，未响应时仍可尝试 TLS 语音。检测不会登录账号或进入频道。")
            }
        }
        .onDisappear { test.stop() }
        .withNotices()
    }

    private func reading(_ label: String, icon: String, _ result: ConnectionReport.Reading?) -> some View {
        let waiting = model.checks.mode == .network
        let skipped = !waiting && model.checks.report != nil && result == nil
        return LabeledContent {
            if let result, !waiting {
                Text(result.text).monospacedDigit().foregroundStyle(result.ok ? Color.leaf : .orange)
            } else {
                Text(skipped ? "已跳过" : "—").foregroundStyle(.secondary)
            }
        } label: {
            Label(label, systemImage: icon)
        }
    }
}
