#if DEBUG && targetEnvironment(simulator)
import Foundation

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
                model.audio.muted = true
                model.audio.deaf = true
                model.audio.pushToTalk = true
                model.configure()
                model.join()
                try await wait("udp") { model.room?.udp == true && model.timeline?.access.send == true }
                model.send("diagnostics")
                try await wait("network timings") { model.quality?.udpRttMs != nil }
                model.send("tunnel", ["enabled": true])
                try await wait("tcp") { model.room?.udp == false }
                model.send("tunnel", ["enabled": false])
                try await wait("udp restore") { model.room?.udp == true }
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
                guard model.audio.muted, model.audio.deaf, model.audio.pushToTalk, model.draft.text.isEmpty,
                      model.history.isEmpty else { throw Failure(step: "state") }
                model.leave()
                try await wait("leave") { !model.connected && model.phase == "offline" }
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
