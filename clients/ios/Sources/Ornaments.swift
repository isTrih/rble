import SwiftUI
import ImageIO

/// The shared Rust layer supplies bounded local PNGs only. A sheet has a
/// single decoded buffer. No display link runs while the scene is inactive.
struct ThemeArtwork: View {
    let path: String
    var animation: ThemeMotion?
    var looping = true
    var cover = true
    var insets: [Int]?
    var sourceWidth = 1
    var sourceHeight = 1
    @State private var still: CGImage?
    @State private var frame: CGImage?
    @Environment(\.scenePhase) private var phase
    @Environment(\.accessibilityReduceMotion) private var reduced

    private var motion: ThemeMotion? { phase == .active && !reduced ? animation : nil }

    private static let cache: NSCache<NSString, CGImage> = {
        let value = NSCache<NSString, CGImage>()
        value.totalCostLimit = 24 * 1024 * 1024
        return value
    }()
    private static var loading = [String: Task<CGImage?, Never>]()
    static func clear() {
        cache.removeAllObjects()
        for task in loading.values { task.cancel() }
        loading.removeAll()
    }
    private static func load(_ file: String) async -> CGImage? {
        if let image = cache.object(forKey: file as NSString) { return image }
        if let task = loading[file] { return await task.value }
        let work = Task.detached(priority: .utility) { () -> CGImage? in
            guard !Task.isCancelled else { return nil }
            guard let source = CGImageSourceCreateWithURL(URL(filePath: file) as CFURL, nil),
                  let info = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
                  let width = info[kCGImagePropertyPixelWidth] as? Int, (1...2048).contains(width),
                  let height = info[kCGImagePropertyPixelHeight] as? Int, (1...2048).contains(height)
            else { return nil }
            return CGImageSourceCreateImageAtIndex(source, 0,
                [kCGImageSourceShouldCacheImmediately: true] as CFDictionary)
        }
        loading[file] = work
        let loaded = await work.value
        guard !work.isCancelled else { return nil }
        loading[file] = nil
        if let loaded { cache.setObject(loaded, forKey: file as NSString, cost: loaded.bytesPerRow * loaded.height) }
        return loaded
    }

    private func caps(_ image: CGImage, size: CGSize) -> EdgeInsets {
        guard let insets, insets.count == 4 else { return .init() }
        // Always leave a center pixel, including when a row is narrower than both caps.
        let x = min(CGFloat(image.width) / CGFloat(sourceWidth),
                    max(0, size.width - 1) / CGFloat(max(1, insets[1] + insets[3])))
        let y = min(CGFloat(image.height) / CGFloat(sourceHeight),
                    max(0, size.height - 1) / CGFloat(max(1, insets[0] + insets[2])))
        return EdgeInsets(top: floor(CGFloat(insets[0]) * y), leading: floor(CGFloat(insets[3]) * x),
                          bottom: floor(CGFloat(insets[2]) * y), trailing: floor(CGFloat(insets[1]) * x))
    }

    var body: some View {
        GeometryReader { box in
            if let image = (motion == nil ? nil : frame) ?? still {
                let paint = Image(decorative: image, scale: 1)
                if cover {
                    paint.resizable().scaledToFill()
                        .frame(width: box.size.width, height: box.size.height).clipped()
                } else {
                    paint.resizable(capInsets: caps(image, size: box.size), resizingMode: .stretch)
                        .frame(width: box.size.width, height: box.size.height)
                }
            }
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
        .onDisappear { still = nil; frame = nil }
        .task(id: phase == .background ? nil : path) {
            still = nil
            guard phase != .background else { return }
            let image = await Self.load(path)
            if !Task.isCancelled { still = image }
        }
        .task(id: motion) {
            frame = nil
            guard let motion, let sheet = await Self.load(motion.path),
                  motion.columns > 0, !motion.delays.isEmpty else { return }
            while !Task.isCancelled {
                for (n, delay) in motion.delays.enumerated() {
                    guard !Task.isCancelled else { return }
                    let area = CGRect(x: n % motion.columns * motion.width,
                                      y: n / motion.columns * motion.height,
                                      width: motion.width, height: motion.height)
                    guard let next = sheet.cropping(to: area) else { return }
                    frame = next
                    do { try await Task.sleep(for: .milliseconds(max(100, delay))) }
                    catch { return }
                }
                if !looping { return }
            }
        }
    }
}

struct DecorationKey: Decodable, Hashable {
    let assetId, revision: Int64
    var motion = false
}

struct Artwork: Decodable {
    let path: String
    let width, height: Int
    let scale, dx, dy, opacity: Double
    let looping: Bool
    let motion: ThemeMotion?
}

struct Decoration: Decodable {
    let kind: String
    let base: Artwork
    let layers: [Artwork]
    let corner: Artwork?
    let canAnimate: Bool
    let insets, padding: [Int]?
    let textColor, linkColor: UInt32?
    let gradient: [UInt32]

    var margins: EdgeInsets {
        guard let p = padding, p.count == 4 else { return .init() }
        return EdgeInsets(top: CGFloat(min(32, p[0])), leading: CGFloat(min(32, p[3])),
                          bottom: CGFloat(min(32, p[2])), trailing: CGFloat(min(32, p[1])))
    }
}

/// The list owns each request. An old row cannot overwrite an updated revision.
struct DecorationReader<Content: View>: View {
    @Environment(Model.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduce
    @Environment(\.scenePhase) private var phase
    let key: DecorationKey?
    @ViewBuilder let content: (Decoration?) -> Content
    @State private var current: DecorationKey?
    @State private var value: Decoration?

    var body: some View {
        let visible = model.files.enabled && !model.background ? key : nil
        let animate = phase == .active && !reduce && model.theme.animations
        let item = visible != nil && visible == current ? value : nil
        // Empty overlays still need a mounted task to load their first image.
        ZStack { content(item) }
            .task(id: visible) {
                current = nil
                value = nil
                guard let visible, let result = await model.files.decoration(visible), !Task.isCancelled else { return }
                current = visible
                value = result
            }
            .task(id: animate && item?.canAnimate == true ? visible : nil) {
                guard animate, item?.canAnimate == true, var next = visible else { return }
                next.motion = true
                guard let result = await model.files.decoration(next), !Task.isCancelled, current == visible else { return }
                value = result
            }
            .onDisappear { value = nil; current = nil }
    }
}

struct ArtworkView: View {
    @Environment(Model.self) private var model
    let art: Artwork
    var cover = false
    var allowOverflow = false
    var insets: [Int]?

    var body: some View {
        GeometryReader { box in
            ThemeArtwork(path: art.path, animation: model.theme.animations ? art.motion : nil,
                         looping: art.looping, cover: cover, insets: insets,
                         sourceWidth: art.width, sourceHeight: art.height)
                .scaleEffect(art.scale)
                .offset(x: box.size.width * art.dx, y: box.size.height * art.dy)
                .opacity(art.opacity)
        }
        .modifier(ArtworkBounds(allowOverflow: allowOverflow))
        .allowsHitTesting(false).accessibilityHidden(true)
    }
}

private struct ArtworkBounds: ViewModifier {
    let allowOverflow: Bool
    func body(content: Content) -> some View {
        if allowOverflow { content } else { content.clipped() }
    }
}

extension Artwork {
    var ratio: CGFloat { CGFloat(max(1, width)) / CGFloat(max(1, height)) }
}

struct Emblem: View {
    let key: DecorationKey?
    var size: CGFloat = 16
    var maxWidth: CGFloat = 76
    var body: some View {
        DecorationReader(key: key) { skin in
            if let art = skin?.base {
                let width = min(maxWidth, size * art.ratio)
                ArtworkView(art: art).frame(width: width, height: width / art.ratio)
            } else {
                Image(systemName: "rosette").foregroundStyle(Color.leaf).frame(width: size, height: size)
            }
        }
        .frame(height: size)
        .accessibilityHidden(true)
    }
}

extension Color {
    static func titleInk(_ hex: String?) -> Color? {
        guard let hex, [7, 9].contains(hex.utf8.count), hex.hasPrefix("#"),
              let rgb = UInt32(hex.dropFirst().prefix(6), radix: 16) else { return nil }
        return .artwork(rgb)
    }
}

struct TitlePlate: View {
    let item: Equipment.Item
    var body: some View {
        DecorationReader(key: item.art) { skin in
            let color = skin?.textColor.map(Color.artwork) ?? Color.titleInk(item.color) ?? .iris
            Glyphs.label(item.text ?? "").fontWeight(.semibold)
                .foregroundStyle(color)
                .padding(.horizontal, 6).padding(.vertical, 2)
                .background {
                    if item.textOnly == true {
                        color.titleSurface
                    } else {
                        Color.softIris
                    }
                    if let skin {
                        if !skin.gradient.isEmpty {
                            LinearGradient(colors: skin.gradient.map(Color.artwork), startPoint: .leading, endPoint: .trailing)
                                .opacity(0.11)
                        }
                        ArtworkView(art: skin.base).opacity(0.12)
                    }
                }
                .clipShape(.rect(cornerRadius: 5))
                .accessibilityLabel("头衔 " + (item.text ?? ""))
        }
    }
}

struct ChatSkin: ViewModifier {
    let key: DecorationKey?
    let forum, mine: Bool
    var bare = false
    func body(content: Content) -> some View {
        if bare { content } else { decorated(content) }
    }

    private func decorated(_ content: Content) -> some View {
        DecorationReader(key: forum ? nil : key) { skin in
            content
                .foregroundStyle(skin?.textColor.map(Color.artwork) ?? Color.primary)
                .tint(skin?.linkColor.map(Color.artwork) ?? Color.iris)
                .padding(skin?.margins ?? EdgeInsets(top: forum ? 2 : 8, leading: forum ? 0 : 12,
                                                    bottom: forum ? 2 : 8, trailing: forum ? 0 : 12))
                .frame(maxWidth: forum ? .infinity : nil, alignment: .leading)
                .background {
                    if let skin {
                        Color.white
                        ArtworkView(art: skin.base, insets: skin.insets).opacity(0.19)
                    } else if !forum {
                        Color.white
                            .clipShape(.rect(topLeadingRadius: 16, bottomLeadingRadius: mine ? 16 : 5,
                                             bottomTrailingRadius: mine ? 5 : 16, topTrailingRadius: 16))
                    }
                }
                .overlay(alignment: .topTrailing) {
                    if let ornament = skin?.corner {
                        let width = min(82, 30 * ornament.ratio)
                        ArtworkView(art: ornament, allowOverflow: true)
                            .frame(width: width, height: width / ornament.ratio).offset(x: 6, y: -7)
                    }
                }
        }
    }
}
