import CryptoKit
import ImageIO
import SwiftUI

struct PortraitKey: Hashable, Sendable {
    let id, revision: Int64
}

struct WatchEquipment: Decodable, Sendable {
    struct Item: Decodable, Sendable {
        let label, color: String?
        let assetId, revision: Int64?

        var text: String? {
            guard let label = label?.trimmingCharacters(in: .whitespacesAndNewlines), !label.isEmpty,
                  label.unicodeScalars.count <= 64,
                  label.unicodeScalars.allSatisfy({ $0.properties.generalCategory != .control }) else { return nil }
            return label
        }

        var tint: Color {
            guard let color, [7, 9].contains(color.utf8.count), color.hasPrefix("#"),
                  let rgb = UInt32(color.dropFirst().prefix(6), radix: 16) else { return .mint }
            // The watch uses a dark surface. Leave even very dark titles readable.
            func component(_ shift: Int) -> Double { 0.42 + Double((rgb >> shift) & 255) * 0.58 / 255 }
            return Color(red: component(16), green: component(8), blue: component(0))
        }
    }
    let avatar, title, badge, avatarFrame, profileBackground: [Item]?
    var face: PortraitKey? { avatar?.first?.art }
    var frame: PortraitKey? { avatarFrame?.first?.art }
}

extension WatchEquipment.Item {
    var art: PortraitKey? {
        guard let id = assetId, let revision, id > 0, revision > 0 else { return nil }
        return PortraitKey(id: id, revision: revision)
    }
}

extension WatchMessage {
    var portrait: PortraitKey? {
        guard content != nil else { return nil }
        if let face = equipment?.face { return face }
        guard let id = avatarAssetId, id > 0 else { return nil }
        return PortraitKey(id: id, revision: 0)
    }
}

// The watch consumes only the validated static portrait or small message preview.
// Reuse the same bounded decoder for public objects and authorized private parts.
struct WatchImageFile: Decodable, Sendable {
    let mime, sha256: String
    let width, height, bytes: Int
    let durationMs: Int?

    func validate(key: String, kind: String, maxMiB: Int, privateIcon: Bool = false) throws {
        let parts = key.split(separator: "/", omittingEmptySubsequences: false)
        guard parts.count == 3, parts[2] == kind,
              parts[0] == "media" || ((kind == "thumbnail" || privateIcon) && parts[0] == "private"),
              (24...128).contains(parts[1].utf8.count),
              parts[1].utf8.allSatisfy({ (48...57).contains($0) || (65...90).contains($0) ||
                  (97...122).contains($0) || $0 == 45 || $0 == 95 }),
              (1...maxMiB * 1024 * 1024).contains(bytes), (1...2048).contains(width),
              (1...2048).contains(height), durationMs ?? 0 == 0, sha256.utf8.count == 64,
              sha256.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }),
              ["image/png", "image/jpeg", "image/webp"].contains(mime) else { throw WatchFailure.invalid }
    }

    func thumbnail(_ data: Data, edge: Int) throws -> CGImage {
        guard data.count == bytes, SHA256.hash(data: data).map({ String(format: "%02x", $0) }).joined() == sha256,
              let source = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary),
              CGImageSourceGetCount(source) == 1,
              let info = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              info[kCGImagePropertyPixelWidth] as? Int == width,
              info[kCGImagePropertyPixelHeight] as? Int == height,
              let image = CGImageSourceCreateThumbnailAtIndex(source, 0, [
                kCGImageSourceThumbnailMaxPixelSize: edge, kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true, kCGImageSourceShouldCacheImmediately: true
              ] as CFDictionary) else { throw WatchFailure.invalid }
        return image
    }
}

enum WatchPreview: Hashable, Sendable {
    case portrait(PortraitKey)
    case background(PortraitKey)
    case photo(Int64)
    case channel(Int64)

    var cacheKey: NSString {
        switch self {
        case .background(let key): "card:\(key.id):\(key.revision)" as NSString
        case .portrait(let key): "avatar:\(key.id):\(key.revision)" as NSString
        case .channel(let id): "channel:\(id)" as NSString
        case .photo(let id): "photo:\(id)" as NSString
        }
    }
}

struct PhotoGrant: Decodable {
    let url, range, sha256: String
    let bytes: Int

    func validatedURL(for file: WatchImageFile, key: String, interval: Range<Int>) throws -> URL {
        guard bytes == file.bytes, sha256 == file.sha256,
              range == "bytes=\(interval.lowerBound)-\(interval.upperBound - 1)",
              url.utf8.count <= 8192, let target = URL(string: url, encodingInvalidCharacters: false),
              target.scheme == "https", target.host != nil, target.user == nil, target.password == nil,
              target.fragment == nil, target.path(percentEncoded: true).hasSuffix("/" + key),
              let query = URLComponents(url: target, resolvingAgainstBaseURL: false)?.queryItems else {
            throw WatchFailure.invalid
        }
        func value(_ name: String) -> String? {
            let matches = query.filter { $0.name == name }
            return matches.count == 1 ? matches.first?.value : nil
        }
        guard value("X-Amz-SignedHeaders") == "host;range",
              let seconds = value("X-Amz-Expires").flatMap(Int.init), (1...60).contains(seconds),
              let signature = value("X-Amz-Signature"), signature.utf8.count == 64,
              signature.allSatisfy(\.isHexDigit) else { throw WatchFailure.invalid }
        return target
    }
}

/// One per signed-in account. Coalesce visible rows for the same object.
@MainActor
final class WatchImages {
    private let cache = NSCache<NSString, CGImage>()
    private var base: Task<URL, Error>?
    private var pending: [WatchPreview: Task<CGImage?, Never>] = [:]

    init() { cache.countLimit = 64; cache.totalCostLimit = 3 * 1024 * 1024 }

    deinit {
        base?.cancel()
        for task in pending.values { task.cancel() }
    }

    func pause() {
        for task in pending.values { task.cancel() }
    }

    func image(_ key: WatchPreview, api: WatchAPI, token: String, cachedOnly: Bool) async -> CGImage? {
        let name = key.cacheKey
        if let image = cache.object(forKey: name) { return image }
        guard !cachedOnly, !Task.isCancelled else { return nil }
        if let task = pending[key] { return await task.value }
        let location = base ?? Task(priority: .background) { try await api.imageBase(token) }
        base = location
        let task = Task(priority: .background) {
            try? await api.preview(key, base: location.value, token: token)
        }
        pending[key] = task
        defer { pending[key] = nil }
        guard let image = await task.value else {
            if case .failure = await location.result { base = nil }
            return nil
        }
        cache.setObject(image, forKey: name, cost: image.bytesPerRow * image.height)
        return image
    }
}

struct WatchAvatar: View {
    @Environment(WatchStore.self) private var store
    let name: String
    let face: PortraitKey?
    let frame: PortraitKey?
    var side: CGFloat = 22
    var away = false
    private struct Request: Equatable { let key: PortraitKey?; let calling: Bool }
    @State private var loaded: (PortraitKey, CGImage)?
    @State private var border: (PortraitKey, CGImage)?

    var body: some View {
        ZStack {
            Circle().fill(Color.indigo.opacity(0.45))
            if let (key, image) = loaded, face == key {
                Image(decorative: image, scale: 2).resizable().scaledToFill()
            } else {
                Text(String(name.prefix(1))).font(.caption2).fontWeight(.semibold)
            }
        }
        .frame(width: side, height: side).clipShape(Circle())
        .overlay {
            if let (key, image) = border, frame == key {
                Image(decorative: image, scale: 2).resizable().scaledToFit()
                    .frame(width: side * 1.33, height: side * 1.33)
            }
        }.overlay(alignment: .bottomTrailing) {
            if away {
                Image(systemName: "moon.fill").font(.system(size: 8)).foregroundStyle(.black)
                    .frame(width: 13, height: 13).background(.yellow, in: Circle()).offset(x: 2, y: 2)
            }
        }.accessibilityHidden(true)
        .task(id: Request(key: face, calling: store.call.room != nil), priority: .background) {
            if let face, loaded?.0 != face, let image = await store.preview(.portrait(face)), !Task.isCancelled {
                loaded = (face, image)
            }
        }
        .task(id: Request(key: frame, calling: store.call.room != nil), priority: .background) {
            if let frame, border?.0 != frame, let image = await store.preview(.portrait(frame)), !Task.isCancelled {
                border = (frame, image)
            }
        }
    }
}

struct MessageIdentity: View {
    @Environment(WatchStore.self) private var store
    let item: WatchMessage
    let trailing: Bool
    var open: (Int64) -> Void

    @ViewBuilder private var portrait: some View {
        let avatar = WatchAvatar(name: item.nickname, face: item.portrait,
                                 frame: item.content == nil ? nil : item.equipment?.frame)
        if item.author > 0, item.author != store.profile?.id, item.content != nil {
            Button { open(item.author) } label: { avatar.frame(width: 30, height: 32).contentShape(Rectangle()) }
                .buttonStyle(.plain).accessibilityLabel("查看\(item.nickname)的资料")
        } else { avatar }
    }

    private var stamp: some View {
        Group {
            if let floor = item.floor { Text("\(floor) 楼") }
            else { Text(Date(timeIntervalSince1970: TimeInterval(item.createdAt)), style: .time) }
        }.foregroundStyle(.secondary).layoutPriority(1)
    }

    var body: some View {
        VStack(alignment: trailing ? .trailing : .leading, spacing: 2) {
            HStack(spacing: 4) {
                if trailing { stamp; Spacer(minLength: 1) } else { portrait }
                Text(verbatim: item.nickname).fontWeight(.semibold).lineLimit(1)
                DeviceMark(item.platform)
                if trailing { portrait } else { Spacer(minLength: 1); stamp }
            }
            if item.content != nil {
                if let title = item.equipment?.title?.first, let text = title.text {
                    Text(verbatim: text).fontWeight(.semibold).foregroundStyle(title.tint).lineLimit(1)
                }
                if let badges = item.equipment?.badge?.prefix(16).compactMap(\.text), !badges.isEmpty {
                    Label(badges.joined(separator: " · "), systemImage: "rosette")
                        .lineLimit(1).foregroundStyle(.secondary)
                }
            }
        }.font(.caption2)
    }
}

struct WatchChannelIcon: View {
    @Environment(WatchStore.self) private var store
    let id: Int64
    @State private var image: CGImage?
    var body: some View {
        Group {
            if let image { Image(decorative: image, scale: 2).resizable().scaledToFill().clipShape(.circle) }
            else { Color.clear }
        }.task(id: store.call.room == nil) { image = await store.preview(.channel(id)) }
    }
}

private struct WatchBadge: View {
    @Environment(WatchStore.self) private var store
    let badge: WatchEquipment.Item
    @State private var image: CGImage?
    var body: some View {
        Group {
            if let image { Image(decorative: image, scale: 2).resizable().scaledToFit() }
            else { Image(systemName: "rosette").foregroundStyle(.mint) }
        }.frame(maxWidth: 38, maxHeight: 20)
            .accessibilityLabel(badge.text ?? "徽章")
            .task(id: badge.art) { if let art = badge.art { image = await store.preview(.portrait(art)) } }
    }
}

struct WatchMember: Identifiable { let id: Int64 }

struct WatchMemberSheet: View {
    @Environment(WatchStore.self) private var store
    @Environment(\.dismiss) private var dismiss
    let member: WatchMember
    let open: (Room) -> Void
    @State private var card: WatchCard?
    @State private var background: CGImage?
    @State private var rim: CGImage?
    @State private var allBadges = false
    @State private var loading = true
    @State private var opening = false

    private var ink: Color {
        guard let code = card?.equipment?.profileBackground?.first?.color, code.hasPrefix("#"),
              [7, 9].contains(code.count), let rgb = UInt32(code.dropFirst().prefix(6), radix: 16) else { return .white }
        return Color(red: Double(rgb >> 16) / 255, green: Double((rgb >> 8) & 255) / 255, blue: Double(rgb & 255) / 255)
    }

    var body: some View {
        ScrollView {
            if let card {
                VStack(alignment: .leading, spacing: 7) {
                    Color.clear.aspectRatio(2.5, contentMode: .fit)
                        .overlay {
                            if let background { Image(decorative: background, scale: 2).resizable().scaledToFill() }
                            else { Image("ProfileHills").resizable().scaledToFill() }
                        }.clipShape(.rect(cornerRadius: 9))
                    HStack {
                        WatchAvatar(name: card.nickname, face: card.equipment?.face ??
                                    card.avatarAssetId.map { PortraitKey(id: $0, revision: 0) },
                                    frame: card.equipment?.frame, side: 32, away: card.away == true)
                        Glyphs.label(card.nickname).font(.headline).foregroundStyle(ink).lineLimit(2)
                    }
                    HStack {
                        Text("Lv.\(card.level)")
                        if card.away == true { Text("暂离").bold().foregroundStyle(.black).padding(3).background(.yellow, in: Capsule()) }
                    }
                    if let titles = card.equipment?.title, !titles.isEmpty {
                        Text(titles.compactMap(\.text).joined(separator: " · ")).font(.caption2)
                    }
                    if let badges = card.equipment?.badge, !badges.isEmpty {
                        HStack(spacing: 4) {
                            ForEach(badges.prefix(3).indices, id: \.self) { i in WatchBadge(badge: badges[i]) }
                            if badges.count > 3 {
                                Button("+\(badges.count - 3)") { allBadges = true }.buttonStyle(.plain)
                            }
                        }.sheet(isPresented: $allBadges) {
                            NavigationStack {
                                List(badges.indices, id: \.self) { i in
                                    HStack { WatchBadge(badge: badges[i]); Text(badges[i].text ?? "") }
                                }.navigationTitle("全部徽章")
                            }
                        }
                    }
                    if let version = card.clientVersion {
                        HStack(spacing: 4) { DeviceMark(version: version); Text(verbatim: version).minimumScaleFactor(0.7).lineLimit(1) }
                    }
                    if let location = card.location { Glyphs.label(location.label) }
                }.font(.caption)
                    .padding(10).frame(maxWidth: .infinity, alignment: .leading)
                    .background(.gray.opacity(0.16), in: .rect(cornerRadius: 15))
                    .overlay {
                        if let rim {
                            let cap = CGFloat(min(rim.width, rim.height)) / 16
                            Image(decorative: rim, scale: 2).resizable(capInsets: EdgeInsets(top: cap, leading: cap, bottom: cap, trailing: cap))
                                .mask {
                                    GeometryReader { box in
                                        let rect = CGRect(origin: .zero, size: box.size)
                                        Path { shape in
                                            shape.addRect(rect)
                                            shape.addRoundedRect(in: rect.insetBy(dx: 13, dy: 13), cornerSize: CGSize(width: 12, height: 12))
                                        }.fill(style: FillStyle(eoFill: true))
                                    }
                                }.padding(-6).allowsHitTesting(false)
                        }
                    }.padding(6)
                if card.id != store.profile?.id {
                    Button("消息") {
                        opening = true
                        Task {
                            if let room = await store.direct(member.id) { dismiss(); open(room) }
                            opening = false
                        }
                    }.disabled(opening).tint(.indigo)
                }
            } else if loading { ProgressView() }
            else { Text("暂时无法查看该成员") }
        }
        .task(id: member.id) {
            card = await store.card(member.id)
            loading = false
            if let id = card?.coverAssetId { background = await store.preview(.background(PortraitKey(id: id, revision: 0))) }
            if let key = card?.equipment?.profileBackground?.first?.art { rim = await store.preview(.background(key)) }
        }
    }
}
