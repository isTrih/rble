import AppKit
import AVFoundation
import Foundation
import Observation

// Called on Rust's session thread. Copy the borrowed bytes before returning.
nonisolated private func receiveNativeEvent(_ bytes: UnsafePointer<UInt8>, _ count: Int) {
    let data = Data(bytes: bytes, count: count)
    DispatchQueue.main.async { Model.shared.receive(data) }
}

struct Account: Decodable, Identifiable {
    let id: Int64
    let username, nickname, bio, permissions: String
    let level, xp: Int64
    var canReadConnections: Bool { ((Int64(permissions) ?? 0) & (1 << 18)) != 0 }
}

struct Channel: Decodable, Identifiable {
    let id: UInt32
    let name: String
    let depth: Int
    let canEnter: Bool?
}

struct Peer: Decodable, Identifiable {
    let session: UInt32
    let userId: Int64?
    let username, display, flag, region: String
    let channel: UInt32
    let level: Int64?
    let muted, selfMuted, deafened, selfDeafened, suppressed: Bool
    var id: UInt32 { session }
}

struct Room: Decodable {
    let session, current: UInt32
    let udp: Bool
    let channels: [Channel]
    let members: [Peer]
    var name: String { channels.first { $0.id == current }?.name ?? "语音频道" }
    var participants: [Peer] { members.filter { $0.channel == current } }
}

struct LoginDevice: Decodable, Identifiable {
    let id, platform, appVersion: String
    let createdAt, expiresAt: Int64
    let iconPackVersion: Int
    let current: Bool
}

struct Access: Decodable, Identifiable {
    let id, at: Int64
    let source, ip: String
    let region: String?
}

struct Grant: Decodable, Identifiable {
    let grantId, cosmeticId: Int64
    let kind, name: String
    let expiresAt: Int64?
    var id: Int64 { grantId }
    var category: String {
        ["badge": "徽章", "avatar": "头像", "avatar_frame": "头像框", "title": "头衔",
         "chat_bubble": "气泡", "profile_background": "资料卡背景", "ui_background": "界面背景"][kind] ?? kind
    }
}

struct AudioDevices: Decodable {
    var inputs = [String]()
    var outputs = [String]()
}
struct Sound: Decodable {
    var speaking = false
    var inputError = false
    var outputError = false
}

enum Panel: String, CaseIterable, Identifiable {
    case voice = "语音"
    case profile = "个人资料"
    case cosmetics = "装扮"
    case devices = "登录设备"
    case history = "连接记录"
    case audio = "音频与显示"
    var id: Self { self }
    var symbol: String {
        switch self {
        case .voice: "waveform"
        case .profile: "person.crop.circle"
        case .cosmetics: "tshirt"
        case .devices: "laptopcomputer.and.iphone"
        case .history: "clock.arrow.circlepath"
        case .audio: "slider.horizontal.3"
        }
    }
}

@Observable
final class Model {
    static let shared = Model()
    var host = "chat.trih.top"
    var resumable = false
    var busy = false
    var account: Account?
    var phase = "offline"
    var online = false
    var panel: Panel = .voice
    var room: Room?
    var talking = Set<UInt32>()
    var sound = Sound()
    var muted = true
    var deaf = false
    var ptt = false
    var pressing = false
    var tunnel = false
    var game = false
    var input = ""
    var output = ""
    var hardware = AudioDevices()
    var sessions = [LoginDevice]()
    var accesses = [Access]()
    var historyTarget: Int64?
    var inventory = [Grant]()
    var equipped = [Int64]()
    var message = ""
    var failed = false
    var suspended = false
    @ObservationIgnored private var reconnectOnWake = false
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private let decoder: JSONDecoder = {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return decoder
    }()

    var connected: Bool { room != nil }
    var status: String {
        switch phase {
        case "connecting": "正在连接"
        case "connected": "语音已连接"
        case "reconnecting": "正在重连"
        default: "未加入语音"
        }
    }

    func start() {
        guard let folder = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first else {
            error("无法打开应用数据目录。")
            return
        }
        let path = folder.appending(path: "top.trih.rble", directoryHint: .isDirectory)
        let ok = path.path.withCString { directory in
            rble_start(directory, receiveNativeEvent)
        }
        if !ok { error("本地服务启动失败，请检查应用数据目录。") }
    }

    func error(_ text: String) {
        failed = true
        message = text
    }
    @discardableResult
    func send(_ operation: String, _ arguments: [String: Any] = [:]) -> Bool {
        var body = arguments
        body["op"] = operation
        guard var data = try? JSONSerialization.data(withJSONObject: body) else {
            error("无法读取提交的内容。")
            return false
        }
        defer { data.resetBytes(in: data.startIndex ..< data.endIndex) }
        let sent = data.withUnsafeBytes { raw in
            guard let start = raw.bindMemory(to: UInt8.self).baseAddress else { return false }
            return rble_send(start, raw.count)
        }
        if !sent { error("客户端暂时不可用，请重试。") }
        return sent
    }
    func navigate(_ destination: Panel, userId: Int64? = nil) {
        release()
        panel = destination
        accesses = []
        historyTarget = nil
        message = ""
        switch destination {
        case .devices: send("devices")
        case .history:
            historyTarget = userId ?? account?.id
            if let historyTarget { send("history", ["user_id": historyTarget]) }
        case .cosmetics: send("inventory")
        case .audio: send("list_audio")
        case .profile: send("refresh")
        case .voice: break
        }
    }
    func join(_ channel: UInt32? = nil) {
        message = ""
        panel = .voice
        historyTarget = nil
        accesses = []
        send("join", channel.map { ["channel": $0] } ?? [:])
    }
    func leave() {
        release()
        generation += 1
        muted = true
        deaf = false
        configure()
        send("leave")
    }
    func setMuted(_ value: Bool) {
        release()
        generation += 1
        guard !value else {
            muted = true
            configure()
            return
        }
        let request = generation
        Task {
            let allowed = await AVCaptureDevice.requestAccess(for: .audio)
            guard request == generation, account != nil, connected else { return }
            guard allowed else {
                error("麦克风未获授权。仍可收听，在系统设置的隐私与安全性中允许 Rble 使用麦克风。")
                return
            }
            muted = false
            deaf = false
            configure()
        }
    }
    func configure() {
        release()
        send("audio", ["options": ["muted": muted, "deaf": deaf, "push_to_talk": ptt,
                                    "input": input, "output": output] as [String: Any]])
    }
    func press() {
        guard ptt, connected, !muted, !deaf, !pressing else { return }
        pressing = send("press", ["down": true])
    }
    func release() {
        if pressing { send("press", ["down": false]) }
        pressing = false
    }
    func sleep() {
        reconnectOnWake = connected
        if reconnectOnWake { leave() }
    }
    func wake() {
        if reconnectOnWake, account != nil { join() }
        reconnectOnWake = false
    }
    func suspend(_ hidden: Bool) {
        suspended = hidden
        if hidden {
            release()
            EmojiArt.discard()
            if panel == .history { navigate(.voice) }
        }
    }
    func wear(_ grant: Grant) {
        var list = equipped
        if let index = list.firstIndex(of: grant.id) { list.remove(at: index) }
        else {
            let replacing = inventory.filter {
                $0.cosmeticId == grant.cosmeticId || ($0.kind == grant.kind && grant.kind != "badge")
            }.map(\.id)
            list.removeAll { replacing.contains($0) }
            list.append(grant.id)
        }
        send("wear", ["grant_ids": list])
    }
    func moveBadge(_ id: Int64, direction: Int) {
        let badges = equipped.filter { value in inventory.contains { $0.id == value && $0.kind == "badge" } }
        guard let index = badges.firstIndex(of: id), badges.indices.contains(index + direction),
              let i = equipped.firstIndex(of: id), let j = equipped.firstIndex(of: badges[index + direction]) else { return }
        var next = equipped
        next.swapAt(i, j)
        send("wear", ["grant_ids": next])
    }

    private struct Header: Decodable { let type: String }
    private struct Ready: Decodable { let host: String; let resumable: Bool }
    private struct Busy: Decodable { let active: Bool }
    private struct Profile: Decodable { let user: Account }
    private struct Items<T: Decodable>: Decodable { let items: T }
    private struct History: Decodable { let userId: Int64; let items: [Access] }
    private struct Inventory: Decodable { let items: [Grant]; let equipped: [Int64] }
    private struct Voice: Decodable { let phase: String; let room: Room? }
    private struct Speaking: Decodable { let sessions: Set<UInt32> }
    private struct Audio: Decodable { let state: Sound }
    private struct Events: Decodable { let online: Bool }
    private struct Response: Decodable { let message: String }

    func receive(_ data: Data) {
        do {
            let type = try decoder.decode(Header.self, from: data).type
            switch type {
            case "ready":
                let ready = try decoder.decode(Ready.self, from: data)
                host = ready.host
                resumable = ready.resumable
            case "busy": busy = try decoder.decode(Busy.self, from: data).active
            case "account":
                if account == nil { message = "" }
                account = try decoder.decode(Profile.self, from: data).user
                if historyTarget != nil, historyTarget != account?.id, account?.canReadConnections != true {
                    navigate(.voice)
                }
            case "signed_out":
                generation += 1
                account = nil
                panel = .voice
                room = nil
                phase = "offline"
                message = ""
                online = false
                muted = true
                deaf = false
                ptt = false
                pressing = false
                tunnel = false
                talking = []
                sound = Sound()
                inventory = []
                equipped = []
                accesses = []
                historyTarget = nil
                sessions = []
                reconnectOnWake = false
            case "devices": sessions = try decoder.decode(Items<[LoginDevice]>.self, from: data).items
            case "audio_devices": hardware = try decoder.decode(Items<AudioDevices>.self, from: data).items
            case "history":
                let history = try decoder.decode(History.self, from: data)
                if panel == .history, historyTarget == history.userId { accesses = history.items }
            case "inventory":
                let inv = try decoder.decode(Inventory.self, from: data)
                inventory = inv.items
                equipped = inv.equipped
            case "voice":
                let state = try decoder.decode(Voice.self, from: data)
                phase = state.phase
                room = state.room
                if state.room == nil { release() }
            case "speaking": talking = try decoder.decode(Speaking.self, from: data).sessions
            case "audio": sound = try decoder.decode(Audio.self, from: data).state
            case "events": online = try decoder.decode(Events.self, from: data).online
            case "notice", "failure":
                message = try decoder.decode(Response.self, from: data).message
                failed = type == "failure"
            default: break
            }
        } catch { self.error("无法解析服务状态。") }
    }
}
