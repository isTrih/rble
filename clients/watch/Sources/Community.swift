import Foundation
import CoreGraphics
import Network
import Security

enum WatchFailure: Error, LocalizedError, Equatable {
    case address, access, expired, busy, request, network, storage, locked, invalid, stale, handoff, microphone, sound, disconnected
    case callBusy, callDenied, callTimeout, callReset, systemCall(Int), voiceNetwork, muteFailed

    var errorDescription: String? {
        switch self {
        case .address: "请填写域名或 IP，不含端口。"
        case .access: "没有此操作的权限"
        case .expired: "登录已失效，请重新登录。"
        case .busy: "操作频繁，请稍后重试。"
        case .request: "请检查输入的内容"
        case .network: "无法连接社区，请检查手表网络。"
        case .storage: "无法保存登录状态"
        case .locked: "请先解锁手表"
        case .invalid: "服务器响应异常"
        case .stale: "频道已更新，请重新打开。"
        case .handoff: "另一台设备正在通话"
        case .microphone: "请在系统设置中允许麦克风访问"
        case .callBusy: "手表已有通话，请先结束后再加入。"
        case .callDenied: "watchOS 未授权本次网络通话，请检查系统限制和手表端版本。"
        case .callTimeout: "等待手表激活通话音频超时，请重试。"
        case .callReset: "手表通话服务已重置，请重新加入。"
        case .systemCall(let code): "手表未能发起网络通话（W\(code)），请重新加入。"
        case .voiceNetwork: "未能连接语音服务器，请检查手表的无线或蜂窝网络。"
        case .muteFailed: "系统未能切换麦克风，请重试。"
        case .sound: "无法启用音频，请检查耳机或扬声器。"
        case .disconnected: "通话已结束，请重新加入。"
        }
    }
}

struct Credential: Codable, Sendable {
    let host, device, renewal: String
    let deadline: Int64

    // No synchronizable item, password or live access token. A new installation
    // on the phone cannot accidentally rotate this watch's device grant.
    private static var query: [String: Any] {
        [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: "com.chaozj.rble.watchkitapp",
         kSecAttrAccount as String: "renewal-v1", kSecAttrSynchronizable as String: false]
    }

    static func load() throws -> Credential? {
        var request = query
        request[kSecReturnData as String] = true
        var item: CFTypeRef?
        let status = SecItemCopyMatching(request as CFDictionary, &item)
        if status == errSecItemNotFound { return nil }
        if status == errSecInteractionNotAllowed { throw WatchFailure.locked }
        guard status == errSecSuccess, let data = item as? Data,
              let credential = try? JSONDecoder().decode(Self.self, from: data) else { throw WatchFailure.storage }
        return credential
    }

    func save() throws {
        let fields: [String: Any] = [
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
            kSecValueData as String: try JSONEncoder().encode(self)
        ]
        var status = SecItemUpdate(Self.query as CFDictionary, fields as CFDictionary)
        if status == errSecItemNotFound {
            status = SecItemAdd(Self.query.merging(fields) { _, new in new } as CFDictionary, nil)
        }
        guard status == errSecSuccess else { throw WatchFailure.storage }
    }

    static func clear() throws {
        let status = SecItemDelete(query as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw WatchFailure.storage }
    }
}

private final class SameServer: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}

struct WatchCard: Decodable, Identifiable, Sendable {
    var coverAssetId: Int64? = nil
    struct Location: Decodable, Sendable { let label: String }
    let id, level: Int64
    let nickname: String
    let away: Bool?
    let avatarAssetId: Int64?
    let equipment: WatchEquipment?
    let clientVersion: String?
    let location: Location?
}

struct WatchProfile: Decodable, Sendable {
    let away: Bool?
    let id: Int64
    let nickname, username: String
}

struct AccountSession: Decodable, Sendable {
    let token, deviceId, resumeToken: String
    let expiresAt, resumeUntil: Int64
    let user: WatchProfile

    // Some servers also emit the legacy camel-case expiry key.
    enum CodingKeys: String, CodingKey {
        case token, user
        case deviceId = "device_id", resumeToken = "resume_token", expiresAt = "expires_at", resumeUntil = "resume_until"
    }
}

struct Room: Decodable, Hashable, Identifiable, Sendable {
    var iconUploadId: Int64? = nil
    let id: UInt32
    let instance, mode, nickname, name, avatar: String
    var title: String { nickname.isEmpty ? name : nickname }
    var isForum: Bool { mode == "forum" }
    var isVoice: Bool { mode == "mixed" || mode == "voice_only" }
    var symbol: String { isForum ? "text.bubble" : mode == "direct" ? "person" : "waveform" }

    func path(_ suffix: String = "", topic: Int64? = nil) throws -> String {
        guard instance.utf8.count == 32, instance.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) || (65...70).contains($0) }),
              (topic ?? 1) > 0 else { throw WatchFailure.invalid }
        return "channels/\(id)\(suffix)?instance=\(instance)" + (topic.map { "&topic=\($0)" } ?? "")
    }
}

struct WatchPortrait: Decodable, Sendable {
    let avatarAssetId: Int64?
    let equipment: WatchEquipment?
    var key: PortraitKey? { equipment?.face ?? avatarAssetId.flatMap { $0 > 0 ? PortraitKey(id: $0, revision: 0) : nil } }
}

struct WatchDestinations: Decodable, Sendable {
    struct Target: Decodable, Sendable { let instance, name: String }
    let source, visit: String
    let destinations: [Target]
}

struct RoomPreview: Decodable, Sendable {
    let peerId: Int64?
    let peerAway: Bool?
    let portrait: WatchPortrait?
    struct Member: Decodable, Identifiable, Sendable {
        let id: Int64
        let nickname: String
        let platform: String?
        let portrait: WatchPortrait?
        let managedMute: Bool?
        let away: Bool?
    }
    let canJoin, canBrowse: Bool
    let announcement, latest: String
    let latestId: Int64?
    let latestBy: String?
    let unread, mentions: Int
    let members: [Member]
}

struct Community: Decodable, Sendable {
    struct Direct: Decodable, Sendable { let room: Room; let preview: RoomPreview }
    struct Layout: Decodable, Sendable {
        struct Section: Decodable, Sendable { let title: String?; let channels: [String] }
        let sections: [Section]
    }
    let channels: [Room]
    let previews: [String: RoomPreview]
    let direct: [Direct]?
    let layout: Layout

    var entries: [Room] {
        var seen = Set<String>()
        let directory = Dictionary(channels.map { ($0.instance, $0) }, uniquingKeysWith: { first, _ in first })
        let ordered = layout.sections.flatMap(\.channels).compactMap { directory[$0] }
        let pairs = (direct ?? []).sorted { ($0.preview.latestId ?? 0) > ($1.preview.latestId ?? 0) }
        return (ordered + channels + pairs.map(\.room)).filter { seen.insert($0.instance).inserted }
    }
    func section(_ room: Room) -> String {
        if room.mode == "direct" { return "私聊" }
        return layout.sections.first { $0.channels.contains(room.instance) }?.title ?? "频道"
    }
    func preview(_ room: Room) -> RoomPreview? {
        previews[room.instance] ?? direct?.first(where: { $0.room.instance == room.instance })?.preview
    }
}

struct WatchMessage: Decodable, Identifiable, Sendable {
    struct Content: Decodable, Sendable, Equatable {
        struct Run: Decodable, Sendable, Equatable {
            struct Mention: Decodable, Sendable, Equatable { let kind: String }
            let text: String
            let code, quote: Bool?
            let mention: Mention?
            let url: String?
        }
        struct Card: Decodable, Sendable, Equatable { let title: String }
        let text: String
        let runs: [Run]?
        let card: Card?
        struct Attachment: Decodable, Sendable, Equatable {
            let kind: String
            let uploadId: Int64?
        }
        struct PhotoSize: Decodable, Sendable, Equatable {
            let uploadId: Int64
            let width, height: Int

            var aspect: CGFloat? {
                guard (1...8192).contains(width), (1...8192).contains(height) else { return nil }
                return min(4, max(0.65, CGFloat(width) / CGFloat(height)))
            }
        }
        let attachments: [Attachment]?
        let imageSizes: [PhotoSize]?
        var photos: [Int64] {
            (attachments ?? []).prefix(4).compactMap { item in
                guard item.kind == "image", let id = item.uploadId, id > 0 else { return nil }
                return id
            }
        }
    }
    let id, author, createdAt: Int64
    let platform: String?
    let nickname: String
    let avatarAssetId: Int64?
    let equipment: WatchEquipment?
    let content: Content?
    let floor: Int?
    var summary: String {
        guard let content else { return "已撤回" }
        if let title = content.card?.title { return title }
        if let runs = content.runs, !runs.isEmpty { return runs.map(\.text).joined() }
        if !content.text.isEmpty { return content.text }
        return content.photos.isEmpty ? "媒体附件 · 请在手机上查看" : ""
    }
}
struct WatchTopic: Decodable, Identifiable, Sendable {
    let id: Int64
    let title, summary: String
    let replies: Int
    let locked, archived: Bool
}
struct History: Decodable, Sendable {
    struct Access: Decodable, Sendable { let send: Bool }
    struct Channel: Decodable, Sendable { let id: UInt32; let instance: String }
    let channel: Channel
    let access: Access
    let messages: [WatchMessage]
    let topics: [WatchTopic]
    let topic: WatchTopic?
    let pins: [WatchMessage]
    let opener: WatchMessage?
    var rows: [WatchMessage] {
        guard let opener, !messages.contains(where: { $0.id == opener.id }) else { return messages }
        return [opener] + messages
    }
}

struct WatchAPI: Sendable {
    private static let network: URLSession = {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpShouldSetCookies = false
        configuration.urlCache = nil
        configuration.urlCredentialStorage = nil
        configuration.timeoutIntervalForRequest = 12
        configuration.timeoutIntervalForResource = 18
        return URLSession(configuration: configuration, delegate: SameServer(), delegateQueue: nil)
    }()
    static let defaultHost = "chat.trih.top"
    let host: String
    private let root: String

    init(_ raw: String) throws {
        let value = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let address = value.isEmpty ? Self.defaultHost : value
        let literal = address.hasPrefix("[") && address.hasSuffix("]") ? String(address.dropFirst().dropLast()) : address
        if let v6 = IPv6Address(literal), !literal.contains("%"), !v6.isMulticast, literal != "::" {
            host = literal
            root = "https://[\(literal)]:64739/api/v1/"
        } else {
            let labels = address.split(separator: ".", omittingEmptySubsequences: false)
            let ip = IPv4Address(address)
            guard address.utf8.count <= 253, address != "0.0.0.0", ip?.isMulticast != true,
                  ip != nil || address.utf8.contains(where: { (97...122).contains($0) }),
                  labels.allSatisfy({ part in
                    !part.isEmpty && part.utf8.count <= 63 && part.first != "-" && part.last != "-" &&
                        part.utf8.allSatisfy { (97...122).contains($0) || (48...57).contains($0) || $0 == 45 }
                  }) else { throw WatchFailure.address }
            host = address
            root = "https://\(address):64739/api/v1/"
        }
    }

    private func request<T: Decodable & Sendable>(_ route: String, method: String = "GET", token: String? = nil,
                                                   body: Data? = nil) async throws -> T {
        guard let url = URL(string: root + route) else { throw WatchFailure.address }
        var req = URLRequest(url: url)
        req.httpMethod = method
        req.httpBody = body
        req.cachePolicy = .reloadIgnoringLocalCacheData
        if body != nil { req.setValue("application/json", forHTTPHeaderField: "Content-Type") }
        if let token { req.setValue("Bearer " + token, forHTTPHeaderField: "Authorization") }
        let (data, response) = try await Self.network.data(for: req)
        guard let http = response as? HTTPURLResponse, http.url == url, data.count <= 4 * 1024 * 1024 else {
            throw WatchFailure.invalid
        }
        switch http.statusCode {
        case 200, 201: break
        case 401: throw route == "login" ? WatchFailure.request : WatchFailure.expired
        case 403: throw WatchFailure.access
        case 409 where route == "voice/tickets": throw WatchFailure.handoff
        case 404, 409: throw WatchFailure.stale
        case 429: throw WatchFailure.busy
        case 500...599: throw WatchFailure.network
        default: throw WatchFailure.request
        }
        let decoder = JSONDecoder()
        if T.self != AccountSession.self { decoder.keyDecodingStrategy = .convertFromSnakeCase }
        do { return try decoder.decode(T.self, from: data) }
        catch { throw WatchFailure.invalid }
    }

    func authenticate(device: String, login: (String, String, String)? = nil,
                      renewal: String? = nil, active: String? = nil) async throws -> AccountSession {
        var version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? ""
        if let build = UInt32(Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String ?? ""), build > 0 {
            version += "+\(build)"
        }
        var body: [String: Any] = ["device": ["device_id": device, "platform": "watchos",
                                            "app_version": version, "icon_pack_version": 0] as [String: Any]]
        var route = "session/resume"
        if let (username, password, invite) = login {
            body["username"] = username
            body["password"] = password
            body["remember"] = true
            route = invite.isEmpty ? "login" : "register"
            if !invite.isEmpty { body["invite_code"] = invite }
        } else if let active { body["active_token"] = active }
        let result: AccountSession = try await request(route, method: "POST", token: renewal,
                                                       body: JSONSerialization.data(withJSONObject: body))
        guard result.deviceId == device, result.token.utf8.count == 43, result.resumeToken.utf8.count == 43,
              result.user.id > 0, result.expiresAt <= result.resumeUntil else { throw WatchFailure.invalid }
        return result
    }
    private struct OK: Decodable { let ok: Bool }
    private struct Ticket: Decodable { let ticket: String }
    private struct Sent: Decodable { let id: Int64 }

    func imageBase(_ token: String) async throws -> URL {
        struct Media: Decodable { let enabled: Bool; let publicBaseUrl: String? }
        let media: Media = try await request("media", token: token)
        guard media.enabled, let base = media.publicBaseUrl, base.utf8.count <= 2048,
              let url = URL(string: base, encodingInvalidCharacters: false),
              url.scheme == "https", url.host != nil, url.user == nil, url.password == nil,
              url.query == nil, url.fragment == nil else { throw WatchFailure.invalid }
        return url
    }

    func preview(_ key: WatchPreview, base: URL, token: String) async throws -> CGImage {
        let file: WatchImageFile
        let objectKey: String
        let edge: Int
        switch key {
        case .portrait(let id), .background(let id):
            struct Portrait: Decodable {
                struct Asset: Decodable { let staticKey: String }
                let id, revision: Int64
                let asset: Asset
                let staticFile: WatchImageFile
            }
            let record: Portrait = try await request("assets/\(id.id)", token: token)
            guard record.id == id.id, record.id > 0, record.revision > 0,
                  id.revision == 0 || id.revision == record.revision else { throw WatchFailure.invalid }
            objectKey = record.asset.staticKey
            file = record.staticFile
            try file.validate(key: objectKey, kind: "primary", maxMiB: 4)
            if case .background = key { edge = 340 } else { edge = 48 }
        case .photo(let id), .channel(let id):
            let icon = key == .channel(id)
            let part = icon ? "primary" : "thumbnail"
            struct Media: Decodable {
                struct Object: Decodable { let kind, key: String; let metadata: WatchImageFile }
                let id: Int64
                let publicBaseUrl, purpose: String
                let objects: [Object]
            }
            let media: Media = try await request("media/\(id)", token: token)
            guard media.id == id, id > 0, media.purpose == (icon ? "channel_icon" : "image"), media.publicBaseUrl == base.absoluteString,
                  let object = media.objects.first(where: { $0.kind == part }) else { throw WatchFailure.invalid }
            objectKey = object.key
            file = object.metadata
            try file.validate(key: objectKey, kind: part, maxMiB: icon ? 4 : 2, privateIcon: icon)
            edge = icon ? 68 : 288
        }

        var data = Data(capacity: file.bytes)
        while data.count < file.bytes {
            try Task.checkCancellation()
            let interval: Range<Int>
            var download: URLRequest
            if objectKey.hasPrefix("private/") {
                let id: Int64
                let part: String
                switch key {
                case .photo(let photo): id = photo; part = "thumbnail"
                case .channel(let icon): id = icon; part = "primary"
                default: throw WatchFailure.invalid
                }
                interval = data.count..<min(data.count + 1_048_576, file.bytes)
                let route = "media/\(id)/parts/\(part)?offset=\(interval.lowerBound)"
                let grant: PhotoGrant = try await request(route, token: token)
                download = URLRequest(url: try grant.validatedURL(for: file, key: objectKey, interval: interval))
                download.setValue(grant.range, forHTTPHeaderField: "Range")
            } else {
                interval = 0..<file.bytes
                download = URLRequest(url: base.appending(path: objectKey))
            }
            // A fresh request to storage never carries an account bearer token.
            download.networkServiceType = .background
            download.setValue("identity", forHTTPHeaderField: "Accept-Encoding")
            let (stream, response) = try await Self.network.bytes(for: download)
            guard let http = response as? HTTPURLResponse, http.url == download.url,
                  http.value(forHTTPHeaderField: "Content-Encoding") == nil else { throw WatchFailure.invalid }
            if objectKey.hasPrefix("private/") {
                let range = "bytes \(interval.lowerBound)-\(interval.upperBound - 1)/\(file.bytes)"
                guard http.statusCode == 206, http.expectedContentLength == interval.count,
                      http.value(forHTTPHeaderField: "Content-Range") == range else { throw WatchFailure.invalid }
            } else {
                guard http.statusCode == 200, http.mimeType == file.mime,
                      http.expectedContentLength == -1 || http.expectedContentLength == file.bytes else {
                    throw WatchFailure.invalid
                }
            }
            for try await byte in stream {
                guard data.count < interval.upperBound else { throw WatchFailure.invalid }
                data.append(byte)
            }
            guard data.count == interval.upperBound else { throw WatchFailure.invalid }
        }
        try Task.checkCancellation()
        return try file.thumbnail(data, edge: edge)
    }

    func logout(_ token: String) async throws {
        let _: OK = try await request("logout", method: "POST", token: token)
    }
    func directory(_ token: String) async throws -> Community {
        try await request("community?inbox=true", token: token)
    }
    func changeStatus(_ token: String, away: Bool) async throws -> WatchProfile {
        struct Response: Decodable { let user: WatchProfile }
        let result: Response = try await request("me", method: "PATCH", token: token,
            body: JSONSerialization.data(withJSONObject: ["away": away]))
        guard result.user.away == away else { throw WatchFailure.invalid }
        return result.user
    }
    func card(_ token: String, member: Int64) async throws -> WatchCard {
        struct Response: Decodable { let members: [WatchCard] }
        let result: Response = try await request("members/cards", method: "POST", token: token,
            body: JSONSerialization.data(withJSONObject: ["ids": [member]]))
        guard let card = result.members.first, card.id == member else { throw WatchFailure.stale }
        return card
    }
    func direct(_ token: String, member: Int64) async throws -> Community.Direct {
        guard member > 0 else { throw WatchFailure.invalid }
        let result: Community.Direct = try await request("direct/\(member)", method: "PUT", token: token)
        guard result.room.mode == "direct", !result.preview.canJoin, result.preview.canBrowse,
              result.preview.peerId == member else { throw WatchFailure.invalid }
        return result
    }

    func destinations(_ token: String, member: Int64) async throws -> WatchDestinations {
        try await request("admin/users/\(member)/voice-move", token: token)
    }

    func moderate(_ token: String, member: Int64, muted: Bool?, visit: String, target: String) async throws {
        let command = muted == nil ? "voice-move" : "voice-mute"
        let payload: [String: Any] = if let muted { ["muted": muted] } else { ["visit": visit, "instance": target] }
        let result: OK = try await request("admin/users/\(member)/\(command)", method: "PUT", token: token,
                                           body: JSONSerialization.data(withJSONObject: payload))
        guard result.ok else { throw WatchFailure.stale }
    }

    func voiceTicket(_ token: String, room: Room, takeover: Bool) async throws -> String {
        let data = try JSONSerialization.data(withJSONObject: ["takeover": takeover, "instance": room.instance] as [String: Any])
        let response: Ticket = try await request("voice/tickets", method: "POST", token: token, body: data)
        return response.ticket
    }
    func history(_ token: String, room: Room, topic: Int64?) async throws -> History {
        let page: History = try await request(room.path(topic: topic), token: token)
        guard page.channel.instance == room.instance, page.channel.id == room.id, page.topic?.id == topic else {
            throw WatchFailure.stale
        }
        return page
    }
    func send(_ token: String, room: Room, topic: Int64?, text: String, nonce: String, reply: Int64?) async throws -> Int64 {
        var message: [String: Any] = ["nonce": nonce, "body": ["text": text]]
        if let reply { message["reply_to"] = reply }
        let data = try JSONSerialization.data(withJSONObject: message)
        let result: Sent = try await request(room.path("/messages", topic: topic), method: "POST", token: token, body: data)
        return result.id
    }
    func read(_ token: String, room: Room, topic: Int64?, through: Int64) async throws {
        let _: OK = try await request(room.path("/read/\(through)", topic: topic), method: "PUT", token: token)
    }
}

// URLSession owns transport on the watch. This ephemeral session has no
// community auth, no persistent cache, and the same no-redirect policy.
@MainActor final class WatchLobby {
    private static let network: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.urlCache = nil
        config.httpShouldSetCookies = false
        config.httpCookieStorage = nil
        config.urlCredentialStorage = nil
        config.timeoutIntervalForRequest = 3
        config.timeoutIntervalForResource = 4
        return URLSession(configuration: config, delegate: SameServer(), delegateQueue: nil)
    }()
    private var lists: Task<(Data, Data), Never>?
    private var checked: ContinuousClock.Instant?

    static func resolve(_ link: String, waiting: Data = Data(), playing: Data = Data()) -> TableRoom? {
        guard link.utf8.count <= 128 else { return nil }
        var result: TableRoom?
        var raw = link
        withUnsafeMutablePointer(to: &result) { context in
            raw.withUTF8 { text in
                waiting.withUnsafeBytes { a in
                    playing.withUnsafeBytes { b in
                        rble_watch_table(UInt(bitPattern: context), text.baseAddress, text.count,
                                         a.bindMemory(to: UInt8.self).baseAddress, a.count,
                                         b.bindMemory(to: UInt8.self).baseAddress, b.count) {
                            ctx, _, _, address, length in
                            guard let dest = UnsafeMutablePointer<TableRoom?>(bitPattern: ctx),
                                  let address, length <= 2048 else { return }
                            dest.pointee = try? JSONDecoder().decode(TableRoom.self, from: Data(bytes: address, count: length))
                        }
                    }
                }
            }
        }
        return result
    }

    private static func read(_ url: URL) async -> Data {
        do {
            let (bytes, response) = try await network.bytes(from: url)
            let limit = 256 * 1024
            guard let http = response as? HTTPURLResponse, http.statusCode == 200,
                  http.url == url, http.expectedContentLength <= limit else { return Data() }
            var data = Data()
            for try await byte in bytes {
                guard data.count < limit else { return Data() }
                data.append(byte)
            }
            return data
        } catch { return Data() }
    }

    func preview(_ invitation: String) async -> TableRoom? {
        // The core creates this URL from a constant origin and a validated
        // room code. Neither request ever includes that code.
        guard let target = Self.resolve(invitation)?.target,
              let waiting = URL(string: "/api/rooms", relativeTo: target)?.absoluteURL,
              let playing = URL(string: "/api/watch", relativeTo: target)?.absoluteURL else { return nil }
        if checked.map({ $0.duration(to: .now) >= .seconds(5) }) ?? true {
            checked = .now
            lists = Task {
                async let a = Self.read(waiting)
                async let b = Self.read(playing)
                return await (a, b)
            }
        }
        guard let (a, b) = await lists?.value, !Task.isCancelled else { return nil }
        return Self.resolve(invitation, waiting: a, playing: b)
    }
}
