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
    var host = "chat.trih.top" {
        didSet { if oldValue != host { players = InlinePlayers() } }
    }
    var busy = false
    private(set) var resetRevision = 0
    var resumable = false
    private(set) var players = InlinePlayers()
    var account: Account? {
        didSet { if oldValue?.id != account?.id { players = InlinePlayers() } }
    }
    private(set) var changingStatus = false
    @ObservationIgnored private var cardRequest: UInt32 = 0
    private(set) var memberCard: PublicCard?
    private(set) var loadingCard = false

    func toggleAway() {
        guard let account, !changingStatus else { return }
        changingStatus = send("away", ["away": account.away != true])
    }

    func fetchCard(_ id: Int64) {
        guard account != nil, id > 0 else { return }
        cardRequest &+= 1
        memberCard = nil
        loadingCard = send("member_card", ["request": cardRequest, "member": id])
    }
    var theme = ServerTheme()
    var online = false
    var phase = "offline"
    var room: Room?
    var talking = Set<UInt32>()
    var sound = Sound()
    var quality: VoiceQuality?
    var debugEnabled = true
    var debugExport: URL?
    var audio = AudioOptions()
    var pressing = false
    private(set) var openingMic = false
    @ObservationIgnored private var audioOperation = 0
    @ObservationIgnored private var joining = 0

    private func cancelInput() {
        microphone.cancel()
        openingMic = false
        audioOperation &+= 1
    }
    var route: CallOutput { hardware.output }
    var inputDevice: CallDevice? { hardware.input }
    var callDevices: [CallDevice] { hardware.devices }
    var switchingDevice: Bool { hardware.selecting }
    @ObservationIgnored private var preparingAudio = false
    @ObservationIgnored private var qualityRevision = 0
    private(set) var callbackStatus: String?
    private var stalledAudio = false
    var audioNeedsRetry: Bool { stalledAudio || sound.inputError || sound.outputError }
    var audioPath: String { hardware.audioPath }
    var audioRate: Int { hardware.sampleRate }
    var selectingPhone: Bool { hardware.selectingPhone }
    func usingDevice(_ device: CallDevice) -> Bool { hardware.using(device) }
    private(set) var pausedAfterUnplug = false
    @ObservationIgnored private var routeCheck: Task<Void, Never>?
    var defaultSpeaker = UserDefaults.standard.object(forKey: "defaultSpeaker") as? Bool ?? true {
        didSet {
            UserDefaults.standard.set(defaultSpeaker, forKey: "defaultSpeaker")
            hardware.preferredSpeaker = defaultSpeaker
            if (route == .speaker || route == .receiver) && !preparingAudio { selectOutput(defaultSpeaker) }
        }
    }
    var tunnel = false
    var sessions = [LoginDevice]()
    var history = [ConnectionRecord]()
    var historyTarget: Int64?
    var moreHistory = false
    var inventory = [Grant]()
    var equipped = [Int64]()
    var places: [Place]?
    @ObservationIgnored private var pendingMention: MentionLink?
    @ObservationIgnored lazy var recipients = RecipientPicker(self)
    var path: [Destination] = [] {
        didSet { if oldValue.last != path.last { selectPage(from: oldValue.last) } }
    }
    private(set) var tableRooms = [String: TableRoom]()
    var timeline: Timeline?
    var restoring: ReadingPosition?
    var messagePosition: MessagePosition?
    private(set) var profileResult: ProfileResult?
    private(set) var submittedRevision = 0
    private(set) var quoteTrail = [Int64]()
    var finding = false
    private(set) var findRequest: UInt32 = 0
    private(set) var match: MessageMatch?
    var findText = "" {
        didSet {
            findRequest &+= 1
            match = nil
        }
    }
    // Oldest first. Only a draft marker is shown outside its conversation.
    private var drafts: [(destination: Destination, draft: Draft)] = []
    func hasDraft(in instance: String, topic: Int64? = nil) -> Bool {
        func matches(_ place: Destination) -> Bool {
            place.instance == instance && (topic == nil || place.topic == topic)
        }
        if let current = path.last, matches(current), draft.unsaved { return true }
        return drafts.contains { matches($0.destination) }
    }
    var selected: Place? { places?.first { $0.instance == path.last?.instance } }
    struct ComposerRequest: Equatable {
        let id = UUID()
        let draft: UUID
        let member: Int64?
        let name: String
    }
    var composerRequest: ComposerRequest?
    func canMention(_ id: Int64) -> Bool {
        guard id > 0, let me = account?.id, me != id, draft.pending == nil,
              let place = selected, !place.direct, let timeline,
              timeline.channel.instance == place.instance, timeline.access.send,
              !place.forum || timeline.topic != nil else { return false }
        return timeline.topic?.archived != true && timeline.topic?.locked != true
    }
    func quickMention(_ member: Int64, name: String) {
        guard canMention(member) else { return }
        closeFind()
        composerRequest = ComposerRequest(draft: draft.id, member: member, name: name)
    }
    var callSheet = false
    var showAdmin = false
    @ObservationIgnored lazy var files = MediaFiles(self)
    @ObservationIgnored lazy var library = ChannelFiles(self)
    var draft = Draft() {
        didSet { if oldValue.id != draft.id { composerRequest = nil; files.cancelDraft() } }
    }
    var directory: Directory?
    var channel: Channel?
    @ObservationIgnored lazy var admin = Management(self)
    var message = ""
    var failed = false
    var protected = false
    let microphone = MicrophoneAccess()
    @ObservationIgnored private let hardware = AudioSession()
    @ObservationIgnored lazy var checks = DeviceCheck(self, hardware: hardware)
    @ObservationIgnored private let window = ReconnectWindow()
    private(set) var background = false
    private(set) var reconnects = 0
    private(set) var visit: ChannelVisit?
    @ObservationIgnored private let live = LiveCall()
    @ObservationIgnored let picture = CallPicture()
    var pictureEnabled = UserDefaults.standard.object(forKey: "autoPicture") as? Bool ?? true {
        didSet {
            UserDefaults.standard.set(pictureEnabled, forKey: "autoPicture")
            picture.automatic(pictureEnabled)
        }
    }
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
    var inCall: Bool { phase != "offline" || connected }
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
            let cache = try FileManager.default.url(for: .cachesDirectory, in: .userDomainMask,
                                                    appropriateFor: nil, create: true)
                .appending(path: "Rble", directoryHint: .isDirectory)
            let build = UInt32(Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String ?? "") ?? 0
            let running = store.path.withCString { directory in
                cache.path.withCString { rble_start_with_cache(directory, $0, build, receiveEvent) }
            }
            if !running {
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
        guard JSONSerialization.isValidJSONObject(body), var data = try? JSONSerialization.data(withJSONObject: body, options: [.withoutEscapingSlashes]) else {
            error("提交内容有误。")
            return false
        }
        defer { data.resetBytes(in: data.startIndex..<data.endIndex) }
        let ok = data.withUnsafeBytes { buffer in
            guard let bytes = buffer.bindMemory(to: UInt8.self).baseAddress else { return false }
            return rble_send(bytes, buffer.count)
        }
        if !ok && op != "table_preview" { error("操作未送出，请稍后重试。") }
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
        cancelInput()
        joining &+= 1
        let request = joining
        if !inCall {
            reconnects = 0
            hardware.preferredSpeaker = defaultSpeaker
        }
        let begin: (Bool) -> Void = { [self] ready in
            guard joining == request else { return }
            guard ready && send("join", id.map { ["channel": $0] } ?? [:]) else {
                if !connected { phase = "offline"; stopHardware() }
                if !ready { error("系统音频暂时不可用。") }
                return
            }
        }
        if !connected { phase = "connecting" }
        if !connected && !audio.deaf { hardware.activate(recording: false, then: begin) }
        else { begin(true) }
    }

    func leave() {
        release()
        joining &+= 1
        cancelInput()
        window.end()
        live.close()
        picture.close()
        audio.muted = true
        if send("leave"), !connected {
            // Join and cancel may coalesce before Rust publishes a roster.
            // In that case there is no later offline event to close audio.
            phase = "offline"
            visit = nil
            interrupted = false
            pausedAfterUnplug = false
            stopHardware()
        }
    }

    func setMuted(_ muted: Bool) {
        release()
        if muted {
            cancelInput()
            audio.muted = true
            configure()
            return
        }
        guard connected, !interrupted, !protected, !preparingAudio else { return }
        microphone.request { [self] permitted in
            guard connected, !interrupted, !protected, !preparingAudio else { return }
            guard permitted else { error("请在系统设置中允许 Rble 使用麦克风。"); return }
            let request = audioOperation
            let wireless = hardware.wireless
            guard prepareRoute() else { return }
            openingMic = true
            hardware.activate(recording: true) { [self] ready in
                defer { finishRoute() }
                guard request == audioOperation else { return }
                openingMic = false
                guard connected, !interrupted, !protected else { return }
                guard ready && AVAudioApplication.shared.recordPermission == .granted else {
                    if wireless || hardware.wireless {
                        pauseHeadset()
                        return
                    }
                    error("无法启用麦克风。")
                    return
                }
                audio.muted = false
                sendAudio()
                refreshRoute()
            }
        }
    }

    func selectOutput(_ speaker: Bool?) {
        selectDevice(speaker.map { $0 ? .speaker : .receiver } ?? .automatic)
    }

    func selectDevice(_ target: CallRoute) {
        guard connected, !interrupted, !protected, !switchingDevice, !openingMic else { return }
        clearMessage()
        switchDevice(target, userInitiated: true)
    }

    private func switchDevice(_ target: CallRoute, userInitiated: Bool) {
        release()
        guard !switchingDevice, prepareRoute() else { return }
        hardware.select(target, recording: !audio.muted) { [self] matched in
            defer { finishRoute() }
            guard inCall, !interrupted else { return }
            if !matched && (target.accessory || hardware.wireless || !audio.muted) {
                pauseHeadset()
                return
            }
            if matched && userInitiated && (target == .speaker || target == .receiver) {
                defaultSpeaker = target == .speaker
            }
            if matched && userInitiated && pausedAfterUnplug && !protected {
                pausedAfterUnplug = false
                audio.deaf = false
                sendAudio()
            }
            if !matched && userInitiated {
                error("系统未切到所选设备，当前输出为\(route.name)。")
            }
        }
    }

    private func pauseHeadset() {
        routeChanged(disconnected: true)
        error("通话设备未接通，已暂停音频。请检查耳机的通话连接，或重新选择扬声器。")
    }

    // Quiet both buses before iOS starts rerouting. The Rust control path
    // keeps the room, server mute flags and the user's preferences untouched.
    private func prepareRoute() -> Bool {
        guard !preparingAudio, send("prepare_audio") else { return false }
        preparingAudio = true
        routeCheck?.cancel()
        stalledAudio = false
        callbackStatus = nil
        return true
    }

    private func finishRoute() {
        guard preparingAudio else { return }
        preparingAudio = false
        hardware.didReopen()
        if inCall { send("reopen_audio") }
        if connected && !interrupted { verifyCallbacks() }
    }

    func toggleOutput() {
        guard connected, !protected, !preparingAudio else { return }
        pausedAfterUnplug = false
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
        // Close gates synchronously before negotiating any output route.
        let active = inCall && !interrupted && (!audio.deaf || !audio.muted)
        let recording = !audio.muted
        let changing = active && hardware.capturing != recording && prepareRoute()
        sendAudio()
        if active && (!preparingAudio || changing) {
            hardware.activate(recording: !audio.muted) { [self] ready in
                defer { if changing { finishRoute() } }
                guard inCall, !interrupted else { return }
                if ready {
                    refreshRoute()
                    if !changing { verifyCallbacks() }
                }
                else { interruption(began: true); error("通话音频暂不可用。") }
            }
        } else if !active {
            routeCheck?.cancel()
            callbackStatus = nil
            stalledAudio = false
        }
    }

    private func sendAudio() {
        do {
            var settings = audio
            if pausedAfterUnplug || (interrupted && !audio.deaf) { settings.temporaryDeaf = true }
            if interrupted { settings.muted = true; settings.deaf = true }
            let options = try object(settings)
            if !send("audio", ["options": options]) {
                // A saturated command queue cannot be allowed to leave an open
                // mic behind a muted UI.
                if audio.muted { send("leave") }
            }
        } catch {
            audio.muted = true
            audio.deaf = true
            send("audio", ["options": ["muted": true, "deaf": true]])
            self.error("请检查系统的音频输出和麦克风权限。")
        }
    }

    func press() {
        guard !pressing, connected, audio.pushToTalk, !audio.muted, !interrupted, !protected, !preparingAudio else { return }
        pressing = send("press", ["down": true])
    }
    func release() {
        if pressing { send("press", ["down": false]); pressing = false }
    }

    func protect(_ inactive: Bool) {
        guard protected != inactive else { return }
        protected = inactive
        microphone.scene(active: !inactive)
        if inactive {
            // iOS can briefly deactivate the scene for the permission sheet.
            // A real move to the background always cancels a pending request.
            if checks.mode != .permission { checks.stop() }
            release()
            clearHistory()
            admin.hideSecrets()
        }
    }

    func enterBackground() {
        guard !background else { return }
        background = true
        files.discardPreviews()
        checks.stop()
        cancelInput()
        if phase == "reconnecting" || phase == "connecting" { window.begin() }
    }

    func resume() {
        // Control Center, permission prompts and system sheets only make
        // the scene inactive. Leave healthy audio, previews and data alone.
        guard background else {
            if inCall {
                live.sync(self)
                if !interrupted && !switchingDevice && (!audio.muted || !audio.deaf) { refreshRoute() }
            }
            return
        }
        background = false
        picture.foreground()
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
        send("refresh_community")
    }

    func restoreAudio(manual: Bool = false) {
        guard inCall, !preparingAudio else { return }
        if interrupted {
            if manual { interruption(began: false, shouldResume: true) }
            return
        }
        let changing = (manual || audioNeedsRetry) && prepareRoute()
        hardware.activate(recording: !audio.muted, revalidate: true) { [self] ready in
            defer { if changing { finishRoute() } }
            guard inCall, !interrupted else { return }
            if ready {
                refreshRoute()
                if !changing { verifyCallbacks() }
            }
            else {
                interruption(began: true)
                error("暂时无法恢复通话音频，请检查其他应用的通话状态。")
            }
        }
    }

    func interruption(began: Bool, shouldResume: Bool = false) {
        if began && checks.listening { checks.stop("试音已中断") }
        guard inCall else { return }
        defer { live.sync(self) }
        if began {
            cancelInput()
            audio.muted = true
            interrupted = true
            configure()
            stopHardware()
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
        hardware.refresh { [self] changed in
            guard inCall, !interrupted, !preparingAudio, !audio.muted || !audio.deaf else { return }
            if hardware.lostHeadset {
                pauseHeadset()
                return
            }
            guard changed else { return }
            release()
            send("reopen_audio")
            verifyCallbacks()
        }
    }

    func checkAudio() {
        if audio.muted && audio.deaf { send("diagnostics") }
        else { verifyCallbacks() }
    }

    // Make two fresh measurements. Old snapshots, network delays and a quiet
    // room are never counted as missing audio callbacks.
    private func sampleAudio() async -> VoiceQuality.Playback? {
        let before = qualityRevision
        guard send("diagnostics") else { return nil }
        for _ in 0..<20 {
            do { try await Task.sleep(for: .milliseconds(25)) } catch { return nil }
            if qualityRevision != before { return quality?.playback }
        }
        return nil
    }

    // A valid RemoteIO handle may stop producing callbacks. Rust checks
    // enabled directions and reopens a stalled device once after 650 ms.
    // Only measure during a transition or a manual check, never in a loop.
    private func verifyCallbacks() {
        routeCheck?.cancel()
        stalledAudio = false
        callbackStatus = nil
        guard let session = room?.session, !preparingAudio, !interrupted,
              !audio.muted || !audio.deaf else { return }
        routeCheck = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(350))
            guard !Task.isCancelled, let self, room?.session == session, !interrupted else { return }
            refreshRoute()
            send("wake_voice")
            guard let first = await sampleAudio() else { return }
            try? await Task.sleep(for: .milliseconds(1_100))
            guard !Task.isCancelled, let second = await sampleAudio(), !Task.isCancelled,
                  let room, room.session == session, !interrupted, !preparingAudio,
                  let me = room.members.first(where: { $0.session == session }) else { return }
            let capture = !audio.muted && !me.muted && !me.suppressed && !me.deafened
            let listen = !audio.deaf && !me.deafened
            let input = !capture || second.inputCallbacks > first.inputCallbacks
            let output = !listen || second.outputCallbacks > first.outputCallbacks
            stalledAudio = !input || !output
            if stalledAudio {
                callbackStatus = !input && !output ? "采集和播放无响应" : !input ? "采集无响应" : "播放无响应"
                error("音频设备没有响应，请点「重新接通音频」。")
            } else {
                callbackStatus = capture && listen ? "采集和播放正常" : capture ? "采集正常" : listen ? "播放正常" : nil
            }
        }
    }

    private func stopHardware() {
        finishRoute()
        routeCheck?.cancel()
        routeCheck = nil
        callbackStatus = nil
        stalledAudio = false
        hardware.stop()
    }

    func inputsChanged() {
        if inCall && !interrupted && !preparingAudio { hardware.refreshChoices() }
    }

    func routeNotice(disconnected: Bool, added: Bool) {
        // Profile changes can temporarily report a lost media port on the
        // way to HFP. The route negotiation owns both closed gates until it
        // has validated the destination, including a genuine unplug.
        guard !preparingAudio else { return }
        routeChanged(disconnected: disconnected, added: added)
    }

    func routeChanged(disconnected: Bool, added: Bool = false) {
        if (disconnected || added) && checks.listening { checks.stop("音频设备已更换，请重新试音") }
        if disconnected && inCall {
            // Losing a headset may select both the loudspeaker and the phone
            // microphone. Invalidate any pending permission callback as well.
            cancelInput()
            pausedAfterUnplug = pausedAfterUnplug || (!interrupted && !audio.deaf)
            audio.muted = true
            audio.deaf = true
            configure()
            stopHardware()
            return
        }
        guard inCall, !interrupted, !hardware.selecting else { return }
        if added && hardware.automatic && !openingMic && !pausedAfterUnplug && (!audio.deaf || !audio.muted) {
            switchDevice(.automatic, userInitiated: false)
        } else {
            refreshRoute()
        }
    }

    func loadHistory(_ id: Int64, append: Bool = false) {
        guard !protected, id == account?.id || account?.canReadConnections == true else { return }
        if append {
            guard historyTarget == id, moreHistory, let cursor = history.last?.id else { return }
            send("history", ["user_id": id, "cursor": cursor])
        } else {
            clearHistory()
            historyTarget = id
            send("history", ["user_id": id])
        }
    }
    func clearHistory() { history = []; historyTarget = nil; moreHistory = false }

    func wear(_ item: Grant, move: Int = 0) {
        var selected = equipped
        if let i = selected.firstIndex(of: item.id) {
            if move == 0 { selected.remove(at: i) }
            else {
                guard item.ordered else { return }
                let ids = Set(inventory.filter { $0.kind == item.kind }.map(\.id))
                let positions = selected.indices.filter { ids.contains(selected[$0]) }
                guard let position = positions.firstIndex(of: i), positions.indices.contains(position + move) else { return }
                selected.swapAt(i, positions[position + move])
            }
        } else {
            // The same item may have both a personal and a role grant.
            let replacing = Set(inventory.filter {
                $0.cosmeticId == item.cosmeticId || (!item.ordered && $0.kind == item.kind)
            }.map(\.id))
            selected.removeAll { replacing.contains($0) }
            if item.ordered {
                let slot = Set(inventory.filter { $0.kind == item.kind }.map(\.id))
                guard selected.filter(slot.contains).count < 16 else {
                    error("头衔和徽章各可佩戴 16 件。")
                    return
                }
            }
            selected.append(item.id)
        }
        send("wear", ["grant_ids": selected])
    }

    func followMention(_ link: MentionLink) {
        pendingMention = link
        resolveMention()
    }

    private func resolveMention() {
        guard let link = pendingMention, let account, let places else { return }
        let dest = link.destination
        guard link.scope == MentionLink.scope(host, account.id),
              let place = places.first(where: { $0.id == dest.channel && $0.instance == dest.instance }),
              place.canBrowse, !place.voiceOnly else { pendingMention = nil; return }
        if path.last != dest { browse(place, topic: dest.topic) }
        guard timeline != nil, path.last == dest else { return }
        pendingMention = nil
        _ = messageAction(["kind": "locate", "id": link.message])
    }

    func browse(_ place: Place, topic: Int64? = nil) {
        guard let id = place.id, place.canBrowse else { return }
        let base = Destination(channel: id, instance: place.instance)
        if let topic {
            path = [base, Destination(channel: id, instance: place.instance, topic: topic)]
        } else { path = [base] }
    }

    private func selectPage(from old: Destination?) {
        if pendingMention?.destination != path.last { pendingMention = nil }
        if !failed && !message.isEmpty { clearMessage() }
        let next = drafts.firstIndex { $0.destination == path.last }.map { drafts.remove(at: $0).draft }
        if let old, account != nil, draft.unsaved,
           places?.contains(where: { $0.id == old.channel && $0.instance == old.instance && $0.canBrowse && !$0.voiceOnly }) == true {
            if drafts.count >= 16 { drafts.removeFirst() }
            drafts.append((old, draft))
        }
        timeline = nil
        restoring = nil
        messagePosition = nil
        clearTrail()
        closeFind()
        recipients.clear()
        files.discardPreviews(includeArtwork: false)
        draft = next ?? Draft()
        if let dest = path.last, let data = try? object(dest) {
            send("browse", ["destination": data])
        } else if account != nil { send("browse") }
    }

    func messageAction(_ action: [String: Any]) -> Bool {
        guard let page = timeline, let dest = path.last, page.channel.instance == dest.instance,
              page.topic?.id == dest.topic else { return false }
        var request: [String: Any] = ["channel": page.channel.id, "instance": page.channel.instance, "action": action]
        if let topic = dest.topic { request["topic"] = topic }
        return send("chat", ["request": request])
    }

    func clearTrail() {
        if !quoteTrail.isEmpty { quoteTrail.removeAll() }
    }

    func returnToQuote() {
        guard let id = quoteTrail.popLast() else { return }
        messagePosition = MessagePosition(target: id, origin: nil)
    }

    func closeFind() {
        guard finding else { return }
        finding = false
        findText = ""
        if timeline != nil {
            _ = messageAction(["kind": "find", "request": findRequest, "query": ""])
        }
    }

    func findMessages() {
        guard finding else { return }
        _ = messageAction(["kind": "find", "request": findRequest, "query": findText])
    }

    func nextMatch(older: Bool) {
        guard finding, let match, match.total > 0 else { return }
        _ = messageAction(["kind": "find_step", "request": match.request, "older": older])
    }

    func submit() {
        let creating = selected?.forum == true && timeline?.topic == nil
        guard (creating ? timeline?.access.createTopic : timeline?.access.send) == true, draft.valid, !files.uploading else { return }
        var body: [String: Any] = ["text": draft.wire.trimmingCharacters(in: .whitespacesAndNewlines)]
        if draft.changedFiles {
            do { body["attachments"] = try object(draft.attachments) }
            catch { self.error("无法发送附件。"); return }
        }
        let nonce = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
        let action: [String: Any]
        if creating {
            let title = draft.title.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !title.isEmpty else { error("请填写帖子标题。"); return }
            let tags = draft.tags.components(separatedBy: CharacterSet(charactersIn: ",， ")).filter { !$0.isEmpty }
            action = ["kind": "start_topic", "nonce": nonce,
                      "draft": ["title": title, "tags": tags, "post": ["body": body, "nonce": nonce]]]
        } else if let id = draft.editing {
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
        case .passwordReset(let text):
            failed = false
            message = text
            resetRevision &+= 1
        case .connectionCheck(let report): checks.receive(report)
        case .soundCheck(let id, let state): checks.receive(id, state)
        case .appearance(let value):
            if account != nil && theme != value { theme = value }
        case .profileResult(let result): profileResult = result
        case .tablePreview(let table):
            guard account != nil, tableRooms[table.code] != table else { return }
            if tableRooms.count >= 64, tableRooms[table.code] == nil, let first = tableRooms.keys.first {
                tableRooms.removeValue(forKey: first)
            }
            tableRooms[table.code] = table
        case .memberCard(let id, let card):
            guard id == cardRequest, account != nil else { return }
            memberCard = card
            loadingCard = false
        case .account(let user):
            changingStatus = false
            if account == nil { MentionAlerts.enable() }
            if let old = account, old.permissions != user.permissions || old.roles != user.roles || old.id != user.id {
                admin.reset()
            }
            account = user
            if !user.manages { showAdmin = false }
            if !user.canReadConnections && historyTarget != user.id { clearHistory() }
            if !user.canManageChannels { directory = nil; channel = nil }
        case .targets(let id, let items): recipients.receive(id, items: items)
        case .direct(let id, let target): recipients.opened(id, destination: target)
        case .forward(let id, let ok): files.forwarded(id, success: ok)
        case .files(let event): library.receive(event)
        case .media(let event): files.receive(event)
        case .signedOut:
            tableRooms.removeAll()
            changingStatus = false
            cardRequest &+= 1
            memberCard = nil
            loadingCard = false
            pendingMention = nil
            MentionAlerts.clear()
            profileResult = nil
            theme = ServerTheme()
            library.reset()
            recipients.clear()
            files.signOut()
            joining &+= 1
            cancelInput()
            window.end()
            visit = nil
            live.close()
            picture.close()
            reconnects = 0
            release()
            admin.reset()
            account = nil
            path = []
            places = nil
            callSheet = false
            showAdmin = false
            drafts.removeAll()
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
            pausedAfterUnplug = false
            clearHistory()
            stopHardware()
            clearMessage()
            ThemeArtwork.clear()
        case .debug(let action, let enabled, let path):
            debugEnabled = enabled
            if action == "clear" { debugExport = nil }
            if let path { debugExport = URL(fileURLWithPath: path) }
        case .quality(let data):
            if connected { quality = data; qualityRevision &+= 1 }
        case .voice(let state, let next):
            let joined = state == "connected" && phase != state
            if room?.udp != next?.udp || next == nil { quality = nil }
            if next?.current != room?.current || next == nil {
                cancelInput()
                release()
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
            if joined { verifyCallbacks() }
            live.sync(self)
            if state == "offline" {
                callSheet = false
                picture.close()
                audio.muted = true
                if pausedAfterUnplug { audio.deaf = false }
                interrupted = false
                pausedAfterUnplug = false
                stopHardware()
            }
        case .speaking(let ids): talking = ids
        case .sound(let state): sound = state
        case .preferences(let value): audio = value
        case .devices(let devices): sessions = devices
        case .history(let id, let cursor, let more, let values):
            if id == historyTarget && (id == account?.id || account?.canReadConnections == true)
                && (history.last?.id ?? 0) == cursor {
                history.append(contentsOf: values)
                moreHistory = more
            }
        case .inventory(let items, let worn): inventory = items; equipped = worn
        case .management(let request):
            let envelope = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
            admin.received(request, data: envelope?["data"] as? [String: Any])
        case .community(let items):
            places = items
            drafts.removeAll { entry in
                !items.contains { $0.id == entry.destination.channel && $0.instance == entry.destination.instance &&
                    $0.canBrowse && !$0.voiceOnly }
            }
            if !path.isEmpty && selected?.canBrowse != true { path = [] }
            resolveMention()
            if selected?.voiceOnly == true {
                if draft.unsaved { draft = Draft() }
                closeFind()
            }
        case .messages(let view, let position, let follow):
            if let view {
                guard view.channel.id == path.last?.channel, view.channel.instance == path.last?.instance,
                      view.topic?.id == path.last?.topic else { return }
                if timeline == nil { restoring = position }
                timeline = view
                if follow {
                    restoring = nil
                    clearTrail()
                    closeFind()
                    messagePosition = MessagePosition(target: nil, origin: nil)
                } else if !quoteTrail.isEmpty {
                    let ids = Set(view.messages.map(\.id))
                    quoteTrail.removeAll { !ids.contains($0) }
                }
                if view.channel.profile.voiceOnly { draft = Draft(); closeFind() }
                resolveMention()
            } else { timeline = nil; restoring = nil; messagePosition = nil; clearTrail(); closeFind() }
        case .messagePosition(let destination, let position):
            if path.last == destination, timeline != nil {
                if position.target == nil { closeFind() }
                if let origin = position.origin {
                    quoteTrail.removeAll { $0 == origin || $0 == position.target }
                    quoteTrail.append(origin)
                } else { clearTrail() }
                messagePosition = position
            }
        case .messageSearch(let destination, let result):
            guard finding, result.request == findRequest, path.last == destination, timeline != nil else { return }
            match = result
            if result.jump, let id = result.selected {
                clearTrail()
                messagePosition = MessagePosition(target: id, origin: nil)
            }
        case .topicGone(let destination):
            guard destination.topic != nil else { return }
            drafts.removeAll { $0.destination == destination }
            if path.last == destination {
                draft = Draft()
                path.removeLast()
                failed = false
                message = "讨论已移除，已返回频道。"
            }
        case .submission(let nonce, let ok):
            if draft.pending == nonce {
                if ok {
                    draft = Draft()
                    submittedRevision &+= 1
                } else { draft.pending = nil }
            } else if let index = drafts.firstIndex(where: { $0.draft.pending == nonce }) {
                if ok { drafts.remove(at: index) } else { drafts[index].draft.pending = nil }
            }
        case .directory(let value): if account?.canManageChannels == true { directory = value }
        case .channel(let value): if account?.canManageChannels == true { channel = value }
        case .connectivity(let up): online = up
        case .mention(let destination, let message):
            if let account {
                MentionAlerts.post(MentionLink(scope: MentionLink.scope(host, account.id),
                                               destination: destination, message: message), inCall: inCall)
            }
        case .notice(let text, let isError):
            if isError { changingStatus = false }
            failed = isError; message = text
        case .unknown: break
        }
    }
}
