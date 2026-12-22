import Foundation

struct ThemeMotion: Decodable, Equatable {
    let path: String
    let width, height, columns: Int
    let delays: [Int]
}

struct ServerTheme: Decodable, Equatable {
    var revision = -1
    var accent, tint: UInt32?
    var font: String?
    var welcome = ""
    var animations = true
    var memberQuality = true
    var shortcuts: [String]?
    var presetIconId = "default"
    var iconUpdateRequired = false
    var background, splash: String?
    var motion: ThemeMotion?
}

struct PublicCard: Decodable, Identifiable {
    var coverAssetId: Int64? = nil
    struct Location: Decodable { let label: String }
    let id: Int64
    let nickname: String
    let level: Int64
    let away: Bool?
    let location: Location?
    let avatarAssetId: Int64?
    let equipment: Equipment?
    let clientVersion: String?
}

struct Account: Decodable, Identifiable {
    var coverAssetId: Int64? = nil
    var away: Bool? = nil
    let id: Int64
    let avatarAssetId: Int64?
    let equipment: Equipment?
    let username, nickname, bio, permissions: String
    let level, xp: Int64
    let roles: [Int64]
    func has(_ bit: Int) -> Bool { ((UInt64(permissions) ?? 0) & (1 << bit)) != 0 }
    var manages: Bool { [1, 2, 3, 4, 5, 6, 7, 14, 15, 16, 17, 19, 21, 22].contains(where: has) }
    var canReadConnections: Bool { ((UInt64(permissions) ?? 0) & (1 << 18)) != 0 }
    var canManageChannels: Bool { ((UInt64(permissions) ?? 0) & (1 << 19)) != 0 }
}

struct VoiceTuning: Codable, Equatable {
    enum Quality: String, Codable { case economy, balanced, high }
    var quality: Quality = .balanced
    var lowCut = false
    var listenLowCut = false
}

struct AudioOptions: Codable {
    var tuning = VoiceTuning()
    var muted = true
    var deaf = false
    var temporaryDeaf: Bool?
    var pushToTalk = false
    var noiseSuppression = true
    var echoCancellation = true
    var joinSound = true
}

struct VoiceQuality: Decodable {
    let udpRttMs, tcpRttMs: UInt32?
    let uplinkGood, uplinkLost, uplinkLate, udpFallbacks: UInt32
    let localSendDrops, localReceiveDrops: UInt64
    let playback: Playback

    struct Playback: Decodable {
        let receivedMs, concealedMs, recoveredMs, driverXruns: UInt64
        let inputCallbacks, outputCallbacks: UInt64
        let inputSignal, outputSignal: UInt64
        let inputUs, outputUs: UInt64?

        func driverDelay(_ microseconds: UInt64?) -> String {
            guard let microseconds else { return "—" }
            return (Double(microseconds) / 1000).formatted(.number.precision(.fractionLength(1))) + " ms"
        }

        var compensation: String {
            let duration = Double(receivedMs) + Double(concealedMs)
            guard duration > 0 else { return "—" }
            return (Double(concealedMs) / duration).formatted(.percent.precision(.fractionLength(2)))
        }
    }

    func delay(udp: Bool) -> String {
        guard let ms = udp ? udpRttMs : tcpRttMs else { return "测量中" }
        return ms == 0 ? "< 1 ms" : "\(ms) ms"
    }
    var loss: String {
        let count = Double(uplinkGood) + Double(uplinkLost)
        return count > 0 ? (Double(uplinkLost) / count).formatted(.percent.precision(.fractionLength(1))) : "—"
    }
}

struct Sound: Decodable {
    var speaking = false
    var inputError = false
    var outputError = false
}

struct VoiceLink: Decodable {
    let transport, grade: String
    let rttMs: Int
    let lossPerMille, latePerMille: Int?
    var label: String { grade == "good" ? "良好" : grade == "fair" ? "一般" : "较差" }
    var path: String { transport == "udp" ? "UDP" : "TCP / TLS" }
    var detail: String {
        var summary = "\(label) · \(path) 往返 \(rttMs) ms"
        if let lossPerMille, let latePerMille {
            summary += String(format: " · 上行丢包 %.1f%% · 迟到 %.1f%%",
                              Double(lossPerMille) / 10, Double(latePerMille) / 10)
        }
        return summary
    }
}

struct Portrait: Decodable {
    let avatarAssetId: Int64?
    let equipment: Equipment?
}

struct Place: Decodable {
    var iconUploadId: Int64? = nil
    let peerId: Int64?
    var peerAway: Bool? = nil
    let portrait: Portrait?
    struct Occupant: Decodable, Identifiable {
        var away: Bool? = nil
        let id: Int64
        let nickname: String
        let portrait: Portrait?
        let managedMute: Bool?
        let quality: VoiceLink?
        let platform: String?
    }
    let id: UInt32?
    let instance, name, avatar, mode, announcement, description, latest: String
    let latestId, latestAt: Int64?
    let latestBy: String?
    let canJoin, canBrowse: Bool
    let unread: Int
    let mentions: Int?
    let mentionTopic: Int64?
    let members: [Occupant]
    var forum: Bool { mode == "forum" }
    var voiceOnly: Bool { mode == "voice_only" }
    var direct: Bool { mode == "direct" }
    var icon: String { direct ? "person.fill" : forum ? "text.bubble" : voiceOnly ? "waveform" : "number" }
    var excerpt: String {
        guard !direct, let latestBy, !latestBy.isEmpty, !latest.isEmpty else { return latest }
        return "\(latestBy) · \(latest)"
    }
    var activity: String? {
        guard let latestAt, latestAt > 0 else { return nil }
        let date = Date(timeIntervalSince1970: TimeInterval(latestAt))
        let calendar = Calendar.autoupdatingCurrent
        if calendar.isDateInToday(date) { return date.formatted(date: .omitted, time: .shortened) }
        if calendar.isDateInYesterday(date) { return "昨天" }
        return date.formatted(.dateTime.month(.defaultDigits).day())
    }
}

struct Destination: Hashable, Codable {
    let channel: UInt32
    let instance: String
    var topic: Int64?
}

struct Topic: Decodable, Identifiable {
    let id, author, createdAt, lastActive, lastMessage: Int64
    let title, nickname, summary: String
    let replies: Int
    let tags: [String]
    let locked, archived, pinned: Bool
}

struct Lane: Decodable {
    var iconUploadId: Int64? = nil
    let id: UInt32?
    let name, avatar, instance: String
    let depth: Int
    let voiceOnly, canEnter: Bool
}

/// Public references have no inventory or expiration fields. A missing
/// label is valid for assets prepared before text fallbacks were supported.
struct Equipment: Decodable, Equatable {
    struct Item: Decodable, Identifiable, Equatable {
        let id: Int64
        let label: String?
        let color: String?
        let textOnly, imageOnly: Bool?
        let backgroundColor: String?
        let assetId, revision: Int64?

        var art: DecorationKey? {
            guard textOnly != true, let assetId, let revision, assetId > 0, revision > 0 else { return nil }
            return DecorationKey(assetId: assetId, revision: revision)
        }

        var text: String? {
            guard let value = label?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !value.isEmpty, value.unicodeScalars.count <= 64,
                  value.unicodeScalars.allSatisfy({ $0.properties.generalCategory != .control }) else { return nil }
            return value
        }
    }
    let title, badge, avatar, avatarFrame, chatBubble, profileBackground, uiBackground: [Item]?
    var titles: [Item] { Array((title ?? []).prefix(16).filter { $0.text != nil }) }
    var nameplate: String? { titles.first?.text }
    var badges: [Item] { Array((badge ?? []).prefix(16).filter { $0.text != nil }) }
}

struct Peer: Decodable, Identifiable {
    let session, channel: UInt32
    let userId, avatarAssetId: Int64?
    let username, display, flag, region: String
    let equipment: Equipment?
    let level: Int64?
    let muted, selfMuted, deafened, selfDeafened, suppressed: Bool
    let volume: Int
    var id: UInt32 { session }
    var location: String { [flag, region].filter { !$0.isEmpty }.joined(separator: " ") }
}

struct Room: Decodable {
    let session, current: UInt32
    let udp: Bool
    let navigation: [Lane]
    let members: [Peer]
    var name: String { navigation.first { $0.id == current }?.name ?? "语音频道" }
    var participants: [Peer] { members.filter { $0.channel == current } }
}

/// A roster update or temporary loss of the connection is not a new visit.
/// Directory metadata may arrive later than the voice roster.
struct ChannelVisit: Equatable {
    let channel: UInt32
    let instance: String
    let name: String
    let count: Int
    let entered: Date

    init(room: Room, previous: Self?, now: Date = .now) {
        let lane = room.navigation.first { $0.id == room.current }
        let key = lane?.instance ?? ""
        channel = room.current
        count = room.participants.count
        if let previous, previous.channel == room.current,
           key.isEmpty || previous.instance.isEmpty || previous.instance == key {
            entered = previous.entered
            instance = key.isEmpty ? previous.instance : key
            name = lane?.name ?? previous.name
        } else {
            entered = now
            instance = key
            name = room.name
        }
    }
}

struct LoginDevice: Decodable, Identifiable {
    let id, platform, appVersion: String
    let createdAt, expiresAt: Int64
    let iconPackVersion: Int
    let current: Bool
}

struct ConnectionRecord: Decodable, Identifiable {
    let id, at: Int64
    let source, ip: String
    let region: String?
}

struct Grant: Decodable, Identifiable {
    let grantId, cosmeticId: Int64
    let textOnly, imageOnly: Bool?
    let label, color, backgroundColor: String?
    let assetId, revision: Int64?
    var title: Equipment.Item {
        Equipment.Item(id: cosmeticId, label: label ?? name, color: color, textOnly: textOnly,
                       imageOnly: imageOnly, backgroundColor: backgroundColor, assetId: assetId, revision: revision)
    }
    var art: DecorationKey? {
        guard textOnly != true, let assetId, let revision, assetId > 0, revision > 0 else { return nil }
        return DecorationKey(assetId: assetId, revision: revision)
    }
    let kind, name: String
    let expiresAt: Int64?
    var id: Int64 { grantId }
    var ordered: Bool { kind == "badge" || kind == "title" }
    var category: String {
        ["badge": "徽章", "avatar": "头像", "avatar_frame": "头像框", "title": "头衔",
         "chat_bubble": "气泡", "profile_background": "资料卡边框", "ui_background": "界面背景"][kind] ?? kind
    }
}

struct ChannelProfile: Codable {
    var iconUploadId: Int64? = nil
    var revision: Int64
    var nickname, avatar, announcement, description, mode: String
    var voiceOnly: Bool {
        get { mode == "voice_only" }
        set { mode = newValue ? "voice_only" : "mixed" }
    }
}

struct Channel: Decodable {
    var iconUploadId: Int64? = nil
    let id: UInt32
    let instance: String
    let profile: ChannelProfile
}

struct Listing: Decodable, Identifiable {
    var iconUploadId: Int64? = nil
    let id: UInt32
    let instance, name, nickname, avatar, mode: String
    var label: String { nickname.isEmpty ? name : nickname }
}

struct ChannelLayout: Codable {
    struct Group: Codable {
        var title: String
        var channels: [String]
    }
    var revision: Int64
    var defaultChannel: String?
    var sections: [Group]
}

struct Directory: Decodable {
    let layout: ChannelLayout
    let channels: [Listing]
}

struct Card: Codable {
    struct Field: Codable {
        var label, value: String
    }
    var title = ""
    var icon = ""
    var fields = [Field]()
    var url: String?
}

struct Post: Decodable, Identifiable {
    struct Quote: Decodable {
        let id: Int64
        let nickname: String
        let summary: String?
    }
    struct Mention: Decodable {
        let kind: String
        let id: Int64?
        var token: String {
            if kind == "everyone" { return "@{all}" }
            return "@{\(kind):\(id ?? 0)}"
        }
    }
    struct Assist: Decodable { let device, code, url: String }
    struct Run: Decodable {
        let assist: Assist?
        let table: String?
        let mention: Mention?
        let text: String
        let bold, italic, strike, quote, code: Bool?
        let url: String?
        let player: VideoLink?
    }
    struct Content: Decodable {
        let text: String
        let runs: [Run]
        var tableCode: String? { runs.first(where: { $0.table != nil })?.table }
        var tableOnly: Bool {
            tableCode != nil && attachments?.isEmpty != false && runs.allSatisfy {
                $0.table != nil || $0.text.allSatisfy(\.isWhitespace)
            }
        }
        let card: Card?
        let attachments: [Attachment]?
        let imageSizes: [PhotoSize]?
    }
    let avatarAssetId: Int64?
    let id, author, createdAt: Int64
    let platform: String?
    let floor: Int?
    let equipment: Equipment?
    let nickname: String
    let editedAt: Int64?
    let content: Content?
    let quote: Quote?
    let pinned: Bool
    func groups(after previous: Self) -> Bool {
        author == previous.author && platform == previous.platform &&
        nickname == previous.nickname && previous.createdAt >= 0 &&
        avatarAssetId == previous.avatarAssetId && equipment == previous.equipment &&
        createdAt >= previous.createdAt && createdAt - previous.createdAt < 300 && !pinned && !previous.pinned &&
        quote == nil && previous.quote == nil && content != nil && previous.content != nil &&
        content?.card == nil && previous.content?.card == nil
    }
    var summary: String {
        let brief = content?.card?.title ?? content?.runs.map(\.text).joined() ?? "消息已撤回"
        let fallback = content?.attachments?.first?.video == true ? "[视频]" : "[图片]"
        return nickname + " · " + (brief.isEmpty ? fallback : String(brief.prefix(80)))
    }
}

struct Timeline: Decodable {
    struct Access: Decodable {
        let send, pin, moderate, configure, createTopic: Bool
        let upload: Bool?
    }
    let channel: Channel
    let access: Access
    let revision: Int64
    let messages, pins: [Post]
    let before, moreTopics, peerRead: Int64?
    let topics: [Topic]
    let topic: Topic?
}

struct Draft {
    let id = UUID()
    var text = ""
    var mentions = [String: String]()
    var replyPrefix: String?
    var replyingTo: Int64?
    var editing: Int64?
    var reference = ""
    var title = ""
    var tags = ""
    var attachments = [Attachment]()
    var changedFiles = false
    var pending: String?
    var unsaved: Bool {
        valid || !title.isEmpty || !tags.isEmpty || editing != nil || replyingTo != nil || pending != nil
    }
    var valid: Bool {
        pending == nil && (!text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !attachments.isEmpty)
    }
}

struct MessagePosition: Equatable {
    let id = UUID()
    let target, origin: Int64?
}

struct ProfileResult: Equatable, Decodable {
    let request: UInt32
    let success: Bool
}

struct ReadingPosition: Decodable, Equatable {
    let id: Int64
    let offset: Int
    let latest: Int64
}

struct MessageMatch: Decodable {
    let request: UInt32
    let index, total: Int
    let selected: Int64?
    let jump: Bool
}

// Discriminate the tagged Rust enum before decoding its payload. Unknown event
// kinds are forward-compatible. Any malformed known event fails the entire read.
enum NativeEvent: Decodable {
    case ready(String, Bool), busy(Bool), account(Account), signedOut
    case tablePreview(TableRoom)
    case memberCard(UInt32, PublicCard?)
    case appearance(ServerTheme)
    case connectionCheck(ConnectionReport), soundCheck(UInt32, SoundProgress)
    case quality(VoiceQuality)
    case debug(String, Bool, String?)
    case voice(String, Room?), speaking(Set<UInt32>), sound(Sound), preferences(AudioOptions)
    case devices([LoginDevice]), history(Int64, Int64, Bool, [ConnectionRecord]), inventory([Grant], [Int64])
    case files(FileUpdate)
    case media(MediaUpdate)
    case messages(Timeline?, ReadingPosition?, Bool), submission(String, Bool), topicGone(Destination)
    case messagePosition(Destination, MessagePosition)
    case mention(Destination, Int64)
    case profileResult(ProfileResult)
    case messageSearch(Destination, MessageMatch)
    case management(UInt32)
    case community([Place]), directory(Directory), channel(Channel)
    case targets(UInt32, [MemberChoice]), direct(UInt32, Destination?), forward(UInt32, Bool)
    case connectivity(Bool), notice(String, Bool), passwordReset(String), unknown

    enum Key: String, CodingKey {
        case table, card, path, enabled, action, theme, target, origin, result, reading, follow
        case type, active, host, resumable, user, items, userId, cursor, more, equipped, phase, room, state, options
        case directory, channel, destination, snapshot, sessions, success, nonce, online, message, request, event
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Key.self)
        func value<T: Decodable>(_ key: Key) throws -> T { try c.decode(T.self, forKey: key) }
        let type: String = try value(.type)
        self = switch type {
        case "ready": try .ready(value(.host), value(.resumable))
        case "busy": try .busy(value(.active))
        case "password_reset": try .passwordReset(value(.message))
        case "account": try .account(value(.user))
        case "table_preview": try .tablePreview(value(.table))
        case "member_card": try .memberCard(value(.request), c.decodeIfPresent(PublicCard.self, forKey: .card))
        case "profile_result": try .profileResult(ProfileResult(from: decoder))
        case "appearance": try .appearance(value(.theme))
        case "signed_out": .signedOut
        case "connection_check": try .connectionCheck(ConnectionReport(from: decoder))
        case "sound_check": try .soundCheck(value(.request), value(.state))
        case "debug": try .debug(value(.action), value(.enabled), c.decodeIfPresent(String.self, forKey: .path))
        case "quality": try .quality(value(.state))
        case "voice": try .voice(value(.phase), value(.room))
        case "speaking": try .speaking(value(.sessions))
        case "audio": try .sound(value(.state))
        case "preferences": try .preferences(value(.options))
        case "devices": try .devices(value(.items))
        case "history": try .history(value(.userId), value(.cursor), value(.more), value(.items))
        case "inventory": try .inventory(value(.items), value(.equipped))
        case "files": try .files(value(.event))
        case "media": try .media(value(.event))
        case "messages": try .messages(value(.snapshot), c.decodeIfPresent(ReadingPosition.self, forKey: .reading),
                                      c.decodeIfPresent(Bool.self, forKey: .follow) ?? false)
        case "message_position": try .messagePosition(value(.destination), MessagePosition(
            target: c.decodeIfPresent(Int64.self, forKey: .target), origin: c.decodeIfPresent(Int64.self, forKey: .origin)))
        case "message_search": try .messageSearch(value(.destination), value(.result))
        case "topic_gone": try .topicGone(value(.destination))
        case "submission": try .submission(value(.nonce), value(.success))
        case "management": try .management(value(.request))
        case "community": try .community(value(.items))
        case "targets": try .targets(value(.request), value(.items))
        case "direct": try .direct(value(.request), c.decodeIfPresent(Destination.self, forKey: .destination))
        case "forward": try .forward(value(.request), value(.success))
        case "admin_directory": try .directory(value(.directory))
        case "channel_profile": try .channel(value(.channel))
        case "events": try .connectivity(value(.online))
        case "mention": try .mention(value(.destination), value(.message))
        case "admin_feedback": try .notice(value(.message), !value(.success))
        case "notice", "failure": try .notice(value(.message), type == "failure")
        default: .unknown
        }
    }
}
