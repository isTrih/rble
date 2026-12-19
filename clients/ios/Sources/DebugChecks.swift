#if DEBUG && targetEnvironment(simulator)
import Foundation
import AVFAudio
import ActivityKit

/// Exercise the actual protocol using an isolated, loopback-only CA. This
/// code is excluded from both release and device builds. No mic is opened.
enum DebugChecks {
    private static var started = false
    private struct Failure: Error { let step: String }
    private static func wait(_ step: String, until condition: () -> Bool) async throws {
        for _ in 0..<150 {
            if condition() { return }
            if Model.shared.failed { throw Failure(step: step) }
            try await Task.sleep(for: .milliseconds(100))
        }
        throw Failure(step: step)
    }

    // Simulate roster loss before a voice join. The network and both audio
    // devices stay closed. A stale end must not undo a headset disconnect.
    private static func interruptions(_ model: Model) throws {
        model.receive(Data(#"{"type":"voice","phase":"reconnecting","room":null}"#.utf8))
        model.audio.muted = false
        model.audio.deaf = false
        model.routeChanged(disconnected: true)
        guard model.audio.muted, model.audio.deaf else { throw Failure(step: "unplug") }
        model.audio.muted = false
        model.audio.deaf = false
        model.interruption(began: true)
        guard model.interrupted, model.audio.muted, model.outputMuted else { throw Failure(step: "pause") }
        model.routeChanged(disconnected: true)
        model.interruption(began: false, shouldResume: true)
        guard !model.interrupted, model.audio.deaf, model.audio.muted else { throw Failure(step: "headset") }
        model.audio.deaf = false
        model.interruption(began: true)
        model.interruption(began: false, shouldResume: false)
        model.interruption(began: false, shouldResume: true)
        guard !model.interrupted, model.outputMuted, model.audio.muted else { throw Failure(step: "end") }
        model.interruption(began: true)
        model.leave()
        guard !model.interrupted, model.phase == "offline" else { throw Failure(step: "canceljoin") }
    }

    private static func permissions() async throws {
        // Neither this fake nor the network checks access a real microphone.
        final class Prompt {
            var value: MicrophoneAccess.Permission = .undetermined
            var answer: CheckedContinuation<Bool, Never>?
            var results = [Bool]()
        }
        let fake = Prompt()
        let access = MicrophoneAccess(read: { fake.value }, prompt: {
            await withCheckedContinuation { fake.answer = $0 }
        })
        access.request { fake.results.append($0) }
        try await wait("permission prompt") { fake.answer != nil }
        access.scene(active: false)
        fake.value = .granted
        fake.answer?.resume(returning: true)
        fake.answer = nil
        try await Task.sleep(for: .milliseconds(30))
        guard access.pending, fake.results.isEmpty else { throw Failure(step: "inactive consent") }
        access.scene(active: true)
        access.scene(active: true)
        guard !access.pending, fake.results == [true] else { throw Failure(step: "deferred consent") }
        fake.value = .undetermined
        access.request { fake.results.append($0) }
        try await wait("background prompt") { fake.answer != nil }
        access.scene(active: false)
        access.cancel()
        fake.value = .granted
        fake.answer?.resume(returning: true)
        fake.answer = nil
        access.scene(active: true)
        try await Task.sleep(for: .milliseconds(30))
        guard fake.results == [true] else { throw Failure(step: "cancel consent") }
        fake.value = .denied
        access.request { fake.results.append($0) }
        guard access.denied, fake.results == [true, false] else { throw Failure(step: "revoked consent") }
        fake.value = .granted
        access.scene(active: true)
        guard !access.denied, fake.results == [true, false] else { throw Failure(step: "settings consent") }
    }

    private static func backgroundCall(_ model: Model, base: URL, expire: Bool) async throws {
        guard let session = model.room?.session, let visit = model.visit, visit.count > 0,
              model.audio.muted, !model.audio.deaf else { throw Failure(step: "invalid call") }
        let attempts = model.reconnects
        try await Task.sleep(for: .milliseconds(500))
        model.send("diagnostics")
        try await wait("playback") { (model.quality?.playback.outputCallbacks ?? 0) > 0 }
        let initial = model.quality?.playback.outputCallbacks ?? 0
        try "ready".write(to: base.appending(path: "switch"), atomically: true, encoding: .utf8)
        try await wait("background") { model.background }
        let start = Date.now
        while model.protected && Date.now.timeIntervalSince(start) < 70 {
            try await Task.sleep(for: .milliseconds(250))
        }
        guard !model.background, !model.protected, Date.now.timeIntervalSince(start) > 30 else {
            throw Failure(step: "foreground")
        }
        try await Task.sleep(for: .seconds(2))
        if expire {
            try await wait("rejoin") { model.reconnects > attempts && model.room?.current == visit.channel && model.room?.udp == true }
        } else if model.room?.session != session || model.reconnects != attempts {
            throw Failure(step: "unnecessary reconnect")
        }
        guard model.visit?.entered == visit.entered, model.audio.pushToTalk,
              model.phase == "connected", model.audio.muted, !model.audio.deaf, !model.interrupted else {
            throw Failure(step: "call continuity")
        }
        model.send("diagnostics")
        try await wait("resumed playback") { (model.quality?.playback.outputCallbacks ?? 0) > (expire ? 0 : initial) }
        let resumed = model.quality?.playback.outputCallbacks ?? 0
        try await Task.sleep(for: .milliseconds(350))
        model.send("diagnostics")
        try await wait("live playback") { (model.quality?.playback.outputCallbacks ?? 0) > resumed }
        guard model.quality?.playback.inputCallbacks == 0 else { throw Failure(step: "mic privacy") }
        model.toggleOutput()
    }

    private static func media(_ model: Model, base: URL) async throws {
        let files = model.files
        try await wait("media permissions") { files.canAvatar && files.allowFile }
        let voice = model.room?.session
        let image = base.appending(path: "photo.png")
        files.pick(avatar: true) { try PickedMedia(image, movie: false) }
        try await wait("avatar") { !files.busy && model.account?.avatarAssetId != nil }
        guard let face = model.account?.avatarAssetId,
              let path = await files.preview(PictureKey(kind: "avatar", id: face)),
              FileManager.default.fileExists(atPath: path) else { throw Failure(step: "avatar preview") }
        files.pick(avatar: false) { try PickedMedia(image, movie: false) }
        try await wait("picture") { !files.busy && model.draft.attachments.count == 1 }
        files.pick(avatar: false) { try PickedMedia(base.appending(path: "sample.mp4"), movie: true) }
        try await wait("video") { !files.busy && model.draft.attachments.count == 2 }
        let parts = model.draft.attachments
        for file in parts {
            guard let target = file.target, let path = await files.preview(target),
                  FileManager.default.fileExists(atPath: path) else { throw Failure(step: "preview") }
        }
        files.addLink("https://outside.invalid/a", video: false)
        guard model.draft.attachments.count == 3, let link = model.draft.attachments.last,
              link.target == nil else { throw Failure(step: "link") }
        files.remove(link)
        model.submit()
        try await wait("media message") { model.draft.pending == nil && model.timeline?.messages.last?.content?.attachments == parts }
        guard let post = model.timeline?.messages.last, let id = parts.last?.uploadId else { throw Failure(step: "post") }
        files.open(id)
        try await wait("primary link") { files.opened?.url.path.hasSuffix("/primary") == true }
        model.draft = Draft(text: "更新说明", editing: post.id)
        model.submit()
        try await wait("retain media") {
            model.draft.pending == nil && model.timeline?.messages.last?.content?.text == "更新说明"
                && model.timeline?.messages.last?.content?.attachments == parts
        }
        _ = model.messageAction(["kind": "withdraw", "id": post.id])
        try await wait("withdraw attachment") { model.timeline?.messages.last?.content == nil }
        guard voice == model.room?.session, model.room?.udp == true else { throw Failure(step: "voice during upload") }
        files.clearAvatar()
        try await wait("clear avatar") { !files.busy && model.account?.avatarAssetId == nil }
    }

    static func runIfRequested(_ model: Model) {
        let env = ProcessInfo.processInfo.environment
        guard !started, env["RBLE_SMOKE"] == "1", let path = env["RBLE_LOCAL_TEST"] else { return }
        started = true
        let base = URL(filePath: path, directoryHint: .isDirectory)
        let admin = env["RBLE_SMOKE_OWNER"] == "1"
        Task {
            var status = "FAIL setup"
            defer { try? status.write(to: base.appending(path: "result"), atomically: true, encoding: .utf8) }
            do {
                let sample = Data(#"{"title":[{"id":1,"label":"👩‍💻 队长"}],"badge":[{"id":2,"label":"首发"},{"id":3},{"id":4,"label":"控制\u0007字符"}]}"#.utf8)
                let equipment = try JSONDecoder().decode(Equipment.self, from: sample)
                guard equipment.nameplate == "👩‍💻 队长", equipment.badges.map(\.id) == [2] else {
                    throw Failure(step: "public appearance")
                }
                try await wait("bootstrap") { model.host == "127.0.0.1" && !model.protected }
                try await permissions()
                let checks = model.checks
                checks.open()
                checks.network()
                let cancelled = checks.request
                model.protect(true)
                guard checks.mode == .idle, checks.request != cancelled else { throw Failure(step: "cancel") }
                model.protect(false)
                checks.network()
                let stale = Data(#"{"type":"sound_check","request":0,"state":{"phase":"playing","progress":50,"level":75}}"#.utf8)
                model.receive(stale)
                guard checks.sample == nil && checks.mode == .network else { throw Failure(step: "stale") }
                try await wait("connection") { checks.report?.request == checks.request }
                guard let report = checks.report, report.voice.ok, report.accounts.ok, report.udp?.ok == true,
                      model.account == nil, model.room == nil else { throw Failure(step: "anonymous") }
                if env["RBLE_SCREENSHOT"] == "1", !admin {
                    try "ready".write(to: base.appending(path: "checked"), atomically: true, encoding: .utf8)
                    try await Task.sleep(for: .seconds(2))
                }
                checks.presented = false
                try await Task.sleep(for: .milliseconds(500))
                let secret = base.appending(path: "login.local")
                let value = try String(contentsOf: secret, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)
                try FileManager.default.removeItem(at: secret)
                let uuid = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
                var fields: [String: Any] = ["host": "127.0.0.1", "remember": false]
                if admin {
                    fields["username"] = "local_test_owner"
                    fields["password"] = value
                } else {
                    fields["username"] = "ios_\(uuid.prefix(16))"
                    fields["password"] = UUID().uuidString
                    fields["invite"] = value
                }
                model.send("login", fields)
                fields.removeAll()
                try await wait("account") { model.account != nil && model.online }
                guard let user = model.account, user.canManageChannels == admin,
                      user.canReadConnections == admin else { throw Failure(step: "roles") }
                if !admin {
                    model.send("profile", ["nickname": "云雀 🎙️", "bio": "语音联调"])
                    try await wait("profile") { model.account?.nickname == "云雀 🎙️" }
                    model.loadHistory(user.id + 1)
                    guard model.historyTarget == nil else { throw Failure(step: "privacy") }
                }
                try interruptions(model)
                let switchApps = env["RBLE_SWITCH_APPS"] == "1"
                model.audio.muted = true
                model.audio.deaf = !switchApps
                model.audio.pushToTalk = true
                model.configure()
                let expire = env["RBLE_EXPIRE"] == "1"
                model.join(expire ? 101 : nil)
                try await wait("udp") { model.room?.udp == true && model.timeline?.access.send == true }
                guard let visit = model.visit, visit.count == model.room?.participants.count,
                      visit.channel == model.room?.current else { throw Failure(step: "visit") }
                let verifyActivity = env["RBLE_LIVE_ACTIVITY"] == "1"
                if verifyActivity {
                    guard ActivityAuthorizationInfo().areActivitiesEnabled else { throw Failure(step: "live activity disabled") }
                    try await wait("live activity") {
                        let calls = Activity<VoiceAttributes>.activities
                        guard calls.count == 1, let state = calls.first?.content.state else { return false }
                        return state.name == visit.name && state.members == visit.count && state.phase == .connected
                    }
                }
                if env["RBLE_MEDIA"] == "1" { try await media(model, base: base) }
                if switchApps { try await backgroundCall(model, base: base, expire: expire) }
                model.send("diagnostics")
                try await wait("network timings") { model.quality?.udpRttMs != nil }
                model.send("tunnel", ["enabled": true])
                try await wait("tcp") { model.room?.udp == false }
                model.send("tunnel", ["enabled": false])
                try await wait("udp restore") { model.room?.udp == true }
                guard model.visit?.entered == visit.entered else { throw Failure(step: "visit reset") }
                model.send("reopen_audio")
                model.loadHistory(user.id)
                try await wait("history") { !model.history.isEmpty }
                model.protect(true)
                model.loadHistory(user.id)
                guard model.history.isEmpty, model.historyTarget == nil, !model.pressing else { throw Failure(step: "privacy") }
                model.protect(false)
                model.send("devices")
                try await wait("devices") { model.sessions.contains { $0.current && $0.platform == "ios" } }
                if admin {
                    model.send("admin_directory")
                    try await wait("directory") { model.directory?.channels.isEmpty == false }
                    guard let key = model.directory?.channels.first?.instance else { throw Failure(step: "directory") }
                    model.send("channel_profile", ["instance": key])
                    try await wait("admin") { model.channel?.instance == key }
                }
                model.draft = Draft(text: "**晚上好**，一起聊聊？ 🎮",
                                    card: Card(title: "今晚的语音", icon: "🎧", fields: [.init(label: "时间", value: "20:00")]))
                model.submit()
                try await wait("card") {
                    model.draft.pending == nil && model.timeline?.messages.last?.author == user.id &&
                    model.timeline?.messages.last?.content?.card?.title == "今晚的语音"
                }
                guard let first = model.timeline?.messages.last else { throw Failure(step: "first") }
                model.draft = Draft(text: "收到！", replyingTo: first.id)
                model.submit()
                try await wait("quote") { model.draft.pending == nil && model.timeline?.messages.last?.quote?.id == first.id }
                guard let reply = model.timeline?.messages.last else { throw Failure(step: "reply") }
                model.draft = Draft(text: "我来了！ 👋", editing: reply.id)
                model.submit()
                try await wait("edit") { model.draft.pending == nil && model.timeline?.messages.last?.content?.text == "我来了！ 👋" }
                if admin {
                    _ = model.messageAction(["kind": "pin", "id": first.id, "pinned": true])
                    try await wait("pin") { model.timeline?.pins.contains { $0.id == first.id } == true }
                }
                try "ready".write(to: base.appending(path: "room"), atomically: true, encoding: .utf8)
                if env["RBLE_SCREENSHOT"] == "1" { try await Task.sleep(for: .seconds(3)) }
                _ = model.messageAction(["kind": "withdraw", "id": first.id])
                try await wait("withdraw") {
                    model.timeline?.messages.last?.quote?.id == first.id && model.timeline?.messages.last?.quote?.summary == nil &&
                    model.timeline?.pins.contains { $0.id == first.id } == false
                }
                _ = model.messageAction(["kind": "withdraw", "id": reply.id])
                try await wait("retract") { model.timeline?.messages.last?.content == nil }
                model.draft.text = "频道草稿"
                let target: UInt32 = model.room?.current == 101 ? 0 : 101
                model.join(target)
                try await wait("switch") { model.room?.current == target && model.timeline?.channel.id == target }
                guard model.visit?.channel == target, model.visit?.entered != visit.entered else { throw Failure(step: "visit move") }
                if verifyActivity {
                    try await wait("activity move") {
                        Activity<VoiceAttributes>.activities.first?.content.state.name == model.visit?.name
                    }
                    model.liveEnabled = false
                    try await wait("activity privacy") { Activity<VoiceAttributes>.activities.isEmpty }
                    model.liveEnabled = true
                    try await wait("activity restart") { Activity<VoiceAttributes>.activities.count == 1 }
                }
                guard model.audio.muted, model.audio.deaf, model.audio.pushToTalk, model.draft.text.isEmpty,
                      model.history.isEmpty else { throw Failure(step: "state") }
                model.leave()
                try await wait("leave") { !model.connected && model.phase == "offline" && model.visit == nil }
                if verifyActivity { try await wait("activity close") { Activity<VoiceAttributes>.activities.isEmpty } }
                model.send("logout")
                try await wait("logout") { model.account == nil && model.sessions.isEmpty }
                status = "PASS"
            } catch let error as Failure {
                status = "FAIL \(error.step)"
                if model.account != nil { model.send("logout") }
            } catch {
                if model.account != nil { model.send("logout") }
            }
        }
    }
}
#endif
