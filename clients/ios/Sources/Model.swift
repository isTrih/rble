import AVFAudio
import Foundation
import Observation

// The FFI buffer is borrowed for this call. The UI never receives PCM,
// access tokens or recovery credentials.
nonisolated private func receiveEvent(_ bytes: UnsafePointer<UInt8>, _ count: Int) {
    let copy = Data(bytes: bytes, count: count)
    DispatchQueue.main.async { Model.shared.receive(copy) }
}

@Observable final class Model {
    static let shared = Model()
    var host = "chat.trih.top"
    var busy = false
    var resumable = false
    var account: Account?
    var online = false
    var phase = "offline"
    var room: Room?
    var talking = Set<UInt32>()
    var sound = Sound()
    var quality: VoiceQuality?
    var audio = AudioOptions()
    var pressing = false
    var speaker = true
    var route = "系统默认"
    var tunnel = false
    var sessions = [LoginDevice]()
    var history = [ConnectionRecord]()
    var historyTarget: Int64?
    var inventory = [Grant]()
    var equipped = [Int64]()
    var timeline: Timeline?
    @ObservationIgnored lazy var files = MediaFiles(self)
    var draft = Draft() {
        didSet { if oldValue.id != draft.id { files.cancelDraft() } }
    }
    var directory: Directory?
    var channel: Channel?
    var message = ""
    var failed = false
    var protected = false
    let microphone = MicrophoneAccess()
    @ObservationIgnored private let hardware = AudioSession()
    @ObservationIgnored lazy var checks = DeviceCheck(self, hardware: hardware)
    @ObservationIgnored private let window = ReconnectWindow()
    @ObservationIgnored private(set) var background = false
    private(set) var reconnects = 0
    private(set) var visit: ChannelVisit?
    @ObservationIgnored private let live = LiveCall()
    var liveEnabled = UserDefaults.standard.object(forKey: "showLiveCall") as? Bool ?? true {
        didSet {
            UserDefaults.standard.set(liveEnabled, forKey: "showLiveCall")
            live.sync(self)
        }
    }
    @ObservationIgnored private var started = false
    private(set) var interrupted = false
    @ObservationIgnored private let decoder: JSONDecoder = {
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        return d
    }()

    var connected: Bool { room != nil }
    var outputMuted: Bool { audio.deaf || interrupted }
    // The roster disappears during a reconnect. The Rust voice intent and
    // its input/output settings remain live until the call is actually over.
    private var inCall: Bool { phase != "offline" || connected }
    var status: String {
        switch phase {
        case "connecting": "正在连接"
        case "connected": "语音已连接"
        case "reconnecting": "正在重连"
        default: "未加入语音"
        }
    }

    func start() {
        guard !started else { return }
        started = true
        do {
            let base = try FileManager.default.url(for: .applicationSupportDirectory,
                                                   in: .userDomainMask, appropriateFor: nil, create: true)
            var store = base.appending(path: "Rble", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: store, withIntermediateDirectories: true)
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try store.setResourceValues(values)
            if !store.path.withCString({ rble_start($0, receiveEvent) }) {
                error("语音内核启动失败。")
            }
        } catch { self.error("无法打开本地数据目录。") }
    }

    func error(_ text: String) { failed = true; message = text }
    func clearMessage() { failed = false; message = "" }

    @discardableResult
    func send(_ op: String, _ payload: [String: Any] = [:]) -> Bool {
        var body = payload
        body["op"] = op
        guard JSONSerialization.isValidJSONObject(body), var data = try? JSONSerialization.data(withJSONObject: body) else {
            error("提交内容有误。")
            return false
        }
        defer { data.resetBytes(in: data.startIndex..<data.endIndex) }
        let ok = data.withUnsafeBytes { buffer in
            guard let bytes = buffer.bindMemory(to: UInt8.self).baseAddress else { return false }
            return rble_send(bytes, buffer.count)
        }
        if !ok { error("操作未送出，请稍后重试。") }
        return ok
    }

    func object<T: Encodable>(_ value: T) throws -> Any {
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        return try JSONSerialization.jsonObject(with: encoder.encode(value))
    }

    func join(_ id: UInt32? = nil) {
        clearMessage()
        release()
        if let id, room?.current == id { return }
        microphone.cancel()
        if !inCall { reconnects = 0 }
        if !connected && !audio.deaf {
            do { try hardware.activate(recording: false) }
            catch { self.error("系统音频暂时不可用。"); return }
        }
        if send("join", id.map { ["channel": $0] } ?? [:]) {
            if !connected { phase = "connecting" }
        } else if !connected { hardware.stop() }
    }

    func leave() {
        release()
        microphone.cancel()
        window.end()
        live.close()
        audio.muted = true
        if send("leave"), !connected {
            // Join and cancel may coalesce before Rust publishes a roster.
            // In that case there is no later offline event to close audio.
            phase = "offline"
            visit = nil
            interrupted = false
            hardware.stop()
        }
    }

    func setMuted(_ muted: Bool) {
        release()
        if muted {
            microphone.cancel()
            audio.muted = true
            configure()
            return
        }
        guard connected, !interrupted, !protected else { return }
        microphone.request { [self] permitted in
            guard connected, !interrupted, !protected else { return }
            guard permitted else { error("请在系统设置中允许 Rble 使用麦克风。"); return }
            do {
                try hardware.activate(recording: true)
                audio.muted = false
                configure()
            } catch { self.error("无法启用麦克风。") }
        }
    }

    func setSpeaker(_ on: Bool) {
        do {
            try hardware.setSpeaker(on)
            speaker = on
            refreshRoute()
        } catch { self.error("无法更改音频输出。") }
    }

    func toggleOutput() {
        guard connected, !protected else { return }
        if interrupted {
            // iOS does not always deliver an interruption-ended notification.
            // Only an explicit tap may attempt to reactivate in that case.
            audio.deaf = false
            interruption(began: false, shouldResume: true)
        } else {
            audio.deaf.toggle()
            configure()
        }
    }

    func configure() {
        release()
        do {
            if inCall && !interrupted && (!audio.deaf || !audio.muted) {
                try hardware.activate(recording: !audio.muted)
            }
            var settings = audio
            if interrupted { settings.muted = true; settings.deaf = true }
            let options = try object(settings)
            if !send("audio", ["options": options]) {
                // A saturated command queue cannot be allowed to leave an open
                // mic behind a muted UI.
                if audio.muted { send("leave") }
            }
            refreshRoute()
        } catch {
            audio.muted = true
            audio.deaf = true
            send("audio", ["options": ["muted": true, "deaf": true]])
            self.error("请检查系统的音频输出和麦克风权限。")
        }
    }

    func press() {
        guard !pressing, connected, audio.pushToTalk, !audio.muted, !interrupted, !protected else { return }
        pressing = send("press", ["down": true])
    }
    func release() {
        if pressing { send("press", ["down": false]); pressing = false }
    }

    func protect(_ inactive: Bool) {
        protected = inactive
        microphone.scene(active: !inactive)
        if inactive {
            // iOS can briefly deactivate the scene for the permission sheet.
            // A real move to the background always cancels a pending request.
            if checks.mode != .permission { checks.stop() }
            release()
            clearHistory()
        }
    }

    func enterBackground() {
        background = true
        files.discardPreviews()
        checks.stop()
        microphone.cancel()
        if phase == "reconnecting" || phase == "connecting" { window.begin() }
    }

    func resume() {
        background = false
        window.end()
        guard account != nil else { return }
        if inCall && !interrupted {
            if !audio.muted && AVAudioApplication.shared.recordPermission != .granted {
                setMuted(true)
                error("麦克风权限已关闭，已为你闭麦。")
            }
            if !audio.deaf || !audio.muted { restoreAudio() }
        }
        if inCall { send("wake_voice") }
        live.sync(self)
        send("refresh")
    }

    func restoreAudio(manual: Bool = false) {
        guard inCall else { return }
        if interrupted {
            if manual { interruption(began: false, shouldResume: true) }
            return
        }
        do {
            try hardware.activate(recording: !audio.muted, revalidate: true)
            route = hardware.description
            if hardware.changedRoute() || manual || sound.inputError || sound.outputError {
                release()
                send("reopen_audio")
            }
        } catch {
            interruption(began: true)
            self.error("暂时无法恢复通话音频，请检查其他应用的通话状态。")
        }
    }

    func interruption(began: Bool, shouldResume: Bool = false) {
        if began && checks.listening { checks.stop("试音已中断") }
        guard inCall else { return }
        defer { live.sync(self) }
        if began {
            microphone.cancel()
            audio.muted = true
            interrupted = true
            configure()
            hardware.stop()
        } else if interrupted {
            interrupted = false
            // Never reopen a microphone automatically. Resume only listening
            // when iOS allows it and the user has not silenced the output.
            if !shouldResume { audio.deaf = true }
            configure()
            if !audio.deaf { send("reopen_audio") }
        }
    }

    private func refreshRoute() {
        route = hardware.description
        if inCall && !interrupted && hardware.changedRoute() {
            release()
            send("reopen_audio")
        }
    }

    func routeChanged(disconnected: Bool, added: Bool = false) {
        if (disconnected || added) && checks.listening { checks.stop("音频设备已更换，请重新试音") }
        if disconnected && inCall {
            // Losing a headset may select both the loudspeaker and the phone
            // microphone. Invalidate any pending permission callback as well.
            microphone.cancel()
            audio.muted = true
            audio.deaf = true
            configure()
            hardware.stop()
        }
        refreshRoute()
    }

    func loadHistory(_ id: Int64) {
        guard !protected, id == account?.id || account?.canReadConnections == true else { return }
        history = []
        historyTarget = id
        send("history", ["user_id": id])
    }
    func clearHistory() { history = []; historyTarget = nil }

    func wear(_ item: Grant, move: Int = 0) {
        var selected = equipped
        if let i = selected.firstIndex(of: item.id) {
            if move == 0 { selected.remove(at: i) }
            else {
                let ids = Set(inventory.filter { $0.kind == "badge" }.map(\.id))
                let badges = selected.indices.filter { ids.contains(selected[$0]) }
                guard let position = badges.firstIndex(of: i), badges.indices.contains(position + move) else { return }
                selected.swapAt(i, badges[position + move])
            }
        } else {
            if item.kind != "badge" {
                let old = Set(inventory.filter { $0.kind == item.kind }.map(\.id))
                selected.removeAll { old.contains($0) }
            }
            selected.append(item.id)
        }
        send("wear", ["grant_ids": selected])
    }

    func messageAction(_ action: [String: Any]) -> Bool {
        guard let page = timeline, page.channel.id == room?.current else { return false }
        let request: [String: Any] = ["channel": page.channel.id, "instance": page.channel.instance, "action": action]
        return send("chat", ["request": request])
    }

    func submit() {
        guard timeline?.access.send == true, draft.valid, !files.uploading else { return }
        var body: [String: Any] = ["text": draft.text.trimmingCharacters(in: .whitespacesAndNewlines)]
        if draft.changedFiles {
            do { body["attachments"] = try object(draft.attachments) }
            catch { self.error("无法发送附件。"); return }
        }
        if let card = draft.card {
            do { body["card"] = try object(card) }
            catch { self.error("无法发送这张卡片。"); return }
        }
        let nonce = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
        let action: [String: Any]
        if let id = draft.editing {
            action = ["kind": "edit", "id": id, "nonce": nonce, "body": body]
        } else {
            var message: [String: Any] = ["body": body, "nonce": nonce]
            if let id = draft.replyingTo { message["reply_to"] = id }
            action = ["kind": "send", "message": message]
        }
        if messageAction(action) { draft.pending = nonce }
    }

    func receive(_ data: Data) {
        guard let event = try? decoder.decode(NativeEvent.self, from: data) else {
            error("应用与语音内核不兼容，请更新 Rble。")
            return
        }
        switch event {
        case .ready(let address, let resume):
            host = address
            resumable = resume
        case .busy(let value):
            busy = value
            if value { checks.stop(); checks.presented = false }
        case .connectionCheck(let report): checks.receive(report)
        case .soundCheck(let id, let state): checks.receive(id, state)
        case .account(let user):
            account = user
            if !user.canReadConnections && historyTarget != user.id { clearHistory() }
            if !user.canManageChannels { directory = nil; channel = nil }
        case .media(let event): files.receive(event)
        case .signedOut:
            files.signOut()
            microphone.cancel()
            window.end()
            visit = nil
            live.close()
            reconnects = 0
            release()
            account = nil
            room = nil
            online = false
            phase = "offline"
            timeline = nil
            directory = nil
            channel = nil
            draft = Draft()
            inventory = []
            equipped = []
            sessions = []
            talking = []
            sound = Sound()
            quality = nil
            audio = AudioOptions()
            tunnel = false
            interrupted = false
            clearHistory()
            hardware.stop()
            clearMessage()
            rble_discard_images()
        case .quality(let data): if connected { quality = data }
        case .voice(let state, let next):
            if room?.udp != next?.udp || next == nil { quality = nil }
            if next?.current != room?.current || next == nil {
                files.discardPreviews()
                microphone.cancel()
                release()
                timeline = nil
                draft = Draft()
            }
            if state == "reconnecting" && phase != state {
                reconnects += 1
                if background { window.begin() }
            }
            if state == "connected" || state == "offline" { window.end() }
            if let next {
                visit = ChannelVisit(room: next, previous: visit)
            } else if state == "offline" {
                visit = nil
            }
            phase = state
            room = next
            live.sync(self)
            if state == "offline" {
                audio.muted = true
                interrupted = false
                hardware.stop()
            }
            route = hardware.description
        case .speaking(let ids): talking = ids
        case .sound(let state): sound = state
        case .preferences(let value): audio = value
        case .devices(let devices): sessions = devices
        case .history(let id, let values):
            if id == historyTarget && (id == account?.id || account?.canReadConnections == true) {
                history = values
            }
        case .inventory(let items, let worn): inventory = items; equipped = worn
        case .messages(let view):
            if view == nil || view?.channel.id == room?.current {
                timeline = view
                if view == nil { draft = Draft() }
            }
        case .submission(let nonce, let ok):
            if draft.pending == nonce {
                if ok { draft = Draft() } else { draft.pending = nil }
            }
        case .directory(let value): if account?.canManageChannels == true { directory = value }
        case .channel(let value): if account?.canManageChannels == true { channel = value }
        case .connectivity(let up): online = up
        case .notice(let text, let isError): failed = isError; message = text
        case .unknown: break
        }
    }
}
