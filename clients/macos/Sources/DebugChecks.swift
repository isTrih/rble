#if DEBUG
import SwiftUI

enum DebugChecks {
    static func startIfRequested() -> Bool {
        if ProcessInfo.processInfo.environment["RBLE_SMOKE"] == "1",
           let dir = ProcessInfo.processInfo.environment["RBLE_LOCAL_TEST"] {
            Task {
                do {
                    try await smoke(URL(filePath: dir, directoryHint: .isDirectory))
                    print("PASS SwiftUI, Rust bridge, TLS, Opus transport negotiation, private history, logout")
                    NSApp.terminate(nil)
                } catch {
                    FileHandle.standardError.write(Data("Desktop flow failed\n".utf8))
                    exit(1)
                }
            }
            return true
        }
        guard let destination = ProcessInfo.processInfo.environment["RBLE_PREVIEW_DIR"] else { return false }
        Task {
            do {
                try await capture(URL(filePath: destination, directoryHint: .isDirectory))
                NSApp.terminate(nil)
            } catch {
                FileHandle.standardError.write(Data("Preview failed\n".utf8))
                exit(1)
            }
        }
        return true
    }
    private static func smoke(_ root: URL) async throws {
        let model = Model.shared
        let invite = try String(contentsOf: root.appending(path: "private/member.invite"), encoding: .utf8)
        func until(_ test: () -> Bool) async throws {
            for _ in 0..<250 {
                if test() { return }
                if model.failed { break }
                try await Task.sleep(for: .milliseconds(40))
            }
            throw CocoaError(.coderInvalidValue)
        }
        model.start()
        try await until { model.host == "127.0.0.1" }
        let username = "mac_" + UUID().uuidString.prefix(8)
        model.send("login", ["host": model.host, "username": username, "password": UUID().uuidString,
                             "invite": invite, "remember": false])
        try await until { model.account != nil && model.online }
        model.send("profile", ["nickname": "小鸟 👋🏽", "bio": "测试"])
        try await until { model.account?.nickname == "小鸟 👋🏽" }
        model.deaf = true
        model.configure()
        model.join()
        try await until { model.room?.udp == true && model.room?.members.first?.display == "小鸟 👋🏽" }
        model.navigate(.history)
        try await until { model.accesses.contains { $0.source == "voice" } }
        model.suspend(true)
        guard model.accesses.isEmpty else { throw CocoaError(.coderInvalidValue) }
        model.suspend(false)
        model.navigate(.devices)
        try await until { model.sessions.contains { $0.current } }
        model.send("logout")
        try await until { model.account == nil && model.room == nil && model.sessions.isEmpty }
    }
    private static func capture(_ directory: URL) async throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let model = Model()
        model.host = "chat.trih.top"
        let canvas = NSHostingView(rootView: Content(model: model).environment(\.colorScheme, .light))
        let rect = NSRect(x: 0, y: 0, width: 970, height: 660)
        let window = NSWindow(contentRect: rect, styleMask: [.borderless], backing: .buffered, defer: false)
        window.appearance = NSAppearance(named: .aqua)
        window.contentView = canvas
        func snapshot(_ name: String) async throws {
            try await Task.sleep(for: .milliseconds(220))
            canvas.layoutSubtreeIfNeeded()
            guard let rep = canvas.bitmapImageRepForCachingDisplay(in: canvas.bounds) else { throw CocoaError(.coderInvalidValue) }
            canvas.cacheDisplay(in: canvas.bounds, to: rep)
            guard let png = rep.representation(using: .png, properties: [:]) else { throw CocoaError(.coderInvalidValue) }
            try png.write(to: directory.appending(path: name + ".png"))
        }
        try await snapshot("login")
        model.account = Account(id: 1, username: "lark", nickname: "云雀 🐣", bio: "", permissions: "1", level: 7, xp: 52)
        model.online = true
        model.phase = "connected"
        model.talking = [2]
        model.room = Room(session: 1, current: 1, udp: true, channels: [
            Channel(id: 0, name: "大厅", depth: 0, canEnter: true),
            Channel(id: 1, name: "一起打游戏 🎮", depth: 1, canEnter: true),
            Channel(id: 2, name: "自习室", depth: 1, canEnter: true)
        ], members: [
            Peer(session: 1, userId: 1, username: "lark", display: "云雀 🐣", flag: "🇨🇳", region: "广东·广州", channel: 1,
                 level: 7, muted: false, selfMuted: true, deafened: false, selfDeafened: false, suppressed: false),
            Peer(session: 2, userId: 2, username: "mocha", display: "摩卡 👩‍💻", flag: "🇨🇳", region: "北京市", channel: 1,
                 level: 4, muted: false, selfMuted: false, deafened: false, selfDeafened: false, suppressed: false)
        ])
        try await snapshot("channel")
        model.panel = .audio
        try await snapshot("emoji")
        window.orderOut(nil)
    }
}
#endif
