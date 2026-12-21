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
    let avatar, title, badge: [Item]?
}

extension WatchMessage {
    var portrait: PortraitKey? {
        guard content != nil else { return nil }
        if let art = equipment?.avatar?.first, let id = art.assetId, let revision = art.revision,
           id > 0, revision > 0 { return PortraitKey(id: id, revision: revision) }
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

    func validate(key: String, kind: String, maxMiB: Int) throws {
        let parts = key.split(separator: "/", omittingEmptySubsequences: false)
        guard parts.count == 3, parts[2] == kind,
              parts[0] == "media" || (kind == "thumbnail" && parts[0] == "private"),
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
    case photo(Int64)

    var cacheKey: NSString {
        switch self {
        case .portrait(let key): "avatar:\(key.id):\(key.revision)" as NSString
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

struct MessageIdentity: View {
    @Environment(WatchStore.self) private var store
    let item: WatchMessage
    let trailing: Bool
    private struct Request: Equatable { let key: PortraitKey?; let calling: Bool }
    @State private var loaded: (PortraitKey, CGImage)?

    private var portrait: some View {
        ZStack {
            Circle().fill(Color.indigo.opacity(0.45))
            if let (key, image) = loaded, item.portrait == key {
                Image(decorative: image, scale: 2).resizable().scaledToFill()
            } else {
                Text(String(item.nickname.prefix(1))).font(.caption2).fontWeight(.semibold)
            }
        }
        .frame(width: 22, height: 22).clipShape(Circle()).accessibilityHidden(true)
        .task(id: Request(key: item.portrait, calling: store.call.room != nil), priority: .background) {
            if loaded?.0 == item.portrait { return }
            loaded = nil
            if let key = item.portrait, let image = await store.preview(.portrait(key)), !Task.isCancelled {
                loaded = (key, image)
            }
        }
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
