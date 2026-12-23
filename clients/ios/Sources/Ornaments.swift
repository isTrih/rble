import SwiftUI
import ImageIO

/// Template density and minimum size never depend on the message.
struct BubbleSlices {
    let scale: CGFloat
    let caps: EdgeInsets

    init(edges: [Int], source: CGSize, pixels: CGSize, unit: CGFloat) {
        func axis(_ first: Int, _ last: Int, _ decoded: CGFloat, _ original: CGFloat) -> (CGFloat, CGFloat) {
            let ratio = decoded / max(1, original)
            let a = min(max(0, decoded - 1), (CGFloat(first) * ratio).rounded())
            let b = min(max(0, decoded - a - 1), (CGFloat(last) * ratio).rounded())
            return (a, b)
        }
        let (left, right) = axis(edges[3], edges[1], pixels.width, source.width)
        let (top, bottom) = axis(edges[0], edges[2], pixels.height, source.height)
        let density = max(pixels.width / max(1, source.width), pixels.height / max(1, source.height)) / max(0.0001, unit)
        scale = density
        caps = EdgeInsets(top: top / density, leading: left / density,
                          bottom: bottom / density, trailing: right / density)
    }
}

/// Fixed regions are ordered clockwise from top-left (corners) and top (edges).
/// The 0…1000 intervals are relative to the strip between the two guides.
struct FixedRegions: Codable, Equatable {
    var corners = [true, true, true, true]
    var edges: [[Int]?] = [nil, nil, nil, nil]

    init() {}

    static func read(_ fields: Fields?) -> Self {
        guard let value = fields?["fixed_regions"] as? Fields,
              let bytes = try? JSONSerialization.data(withJSONObject: value),
              let result = try? JSONDecoder().decode(Self.self, from: bytes),
              result.corners.count == 4, result.edges.count == 4,
              result.edges.compactMap({ $0 }).allSatisfy({ $0.count == 2 && 0 < $0[0] && $0[0] < $0[1] && $0[1] < 1000 })
        else { return Self() }
        return result
    }

    var fields: Fields {
        ["corners": corners, "edges": edges.map { ($0 as Any?) ?? NSNull() }]
    }

    func layout(_ insets: [Int], width: Int, height: Int, unit: CGFloat,
                target: CGSize = .zero, image: CGImage? = nil) -> [Float] {
        guard corners.count == 4, edges.count == 4, insets.count == 4 else { return [] }
        var data = [width, height] + insets
        data += corners.map { $0 ? 1 : 0 }
        for pair in edges { data += pair ?? [0, 0] }
        data += [image?.width ?? 0, image?.height ?? 0]
        guard data.count == 20, data.allSatisfy({ (0...8192).contains($0) }) else { return [] }
        let input = data.map(Int32.init)
        var output = Array(repeating: Float.zero, count: 138)
        let count = rble_slices(input, input.count, Float(unit), Float(target.width), Float(target.height), &output, 138)
        guard count >= 2, count <= output.count else { return [] }
        output.removeLast(output.count - count)
        return output
    }

    func minimum(_ insets: [Int], width: Int, height: Int, unit: CGFloat) -> CGSize {
        let values = layout(insets, width: width, height: height, unit: unit)
        return values.count == 2 ? CGSize(width: CGFloat(values[0]), height: CGFloat(values[1])) : .zero
    }
}

private struct SliceImage: View {
    let image: CGImage
    let plan: [Float]
    let frame: Bool

    /// Only legacy solid covers need a cutout. A translucent frame may
    /// include opaque artwork at its center, so inspect the whole alpha map.
    private var opaqueCover: Bool {
        guard frame else { return false }
        if [.none, .noneSkipFirst, .noneSkipLast].contains(image.alphaInfo) { return true }
        let side = 32
        guard let test = CGContext(data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: side * 4,
                                   space: CGColorSpaceCreateDeviceRGB(),
                                   bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue),
              let pixels = test.data?.assumingMemoryBound(to: UInt8.self) else { return false }
        test.interpolationQuality = .high
        test.setBlendMode(.copy)
        test.draw(image, in: CGRect(x: 0, y: 0, width: side, height: side))
        return stride(from: 3, to: side * side * 4, by: 4).allSatisfy { pixels[$0] == 255 }
    }

    var body: some View {
        let opaque = opaqueCover
        Canvas { context, size in
            guard plan.count >= 10 else { return }
            if opaque {
                let bounds = CGRect(origin: .zero, size: size)
                var mask = Path(bounds)
                mask.addRoundedRect(in: bounds.insetBy(dx: 10, dy: 10), cornerSize: CGSize(width: 18, height: 18))
                context.clip(to: mask, style: FillStyle(eoFill: true))
            }
            context.withCGContext { cg in
                // Use the actual device transform, including a fractional layer
                // origin. Adjacent patches share snapped end points, never widths.
                let sx = min(1, size.width / max(1, CGFloat(plan[0])))
                let sy = min(1, size.height / max(1, CGFloat(plan[1])))
                func point(_ i: Int) -> CGPoint {
                    let p = CGPoint(x: CGFloat(plan[i]) * sx, y: CGFloat(plan[i+1]) * sy)
                    let pixel = cg.convertToDeviceSpace(p)
                    return cg.convertToUserSpace(CGPoint(x: pixel.x.rounded(), y: pixel.y.rounded()))
                }
                let bounds = CGRect(x: 0, y: 0, width: image.width, height: image.height)
                cg.setShouldAntialias(false)
                cg.interpolationQuality = .medium
                for i in stride(from: 2, to: plan.count, by: 8) {
                    let crop = CGRect(x: CGFloat(plan[i]), y: CGFloat(plan[i+1]),
                                      width: CGFloat(plan[i+2] - plan[i]), height: CGFloat(plan[i+3] - plan[i+1]))
                    let start = point(i+4), end = point(i+6)
                    let target = CGRect(origin: start, size: CGSize(width: end.x - start.x, height: end.y - start.y))
                    // A one-pixel sampling gutter prevents transparent edge bleed.
                    // Only the non-overlapping target owns the output alpha.
                    let source = crop.insetBy(dx: -1, dy: -1).intersection(bounds)
                    guard !target.isEmpty, !crop.isEmpty, let tile = image.cropping(to: source) else { continue }
                    let x = target.width / crop.width, y = target.height / crop.height
                    cg.saveGState()
                    cg.clip(to: target)
                    cg.translateBy(x: start.x + (source.minX - crop.minX) * x,
                                   y: end.y + (source.maxY - crop.maxY) * y)
                    cg.scaleBy(x: x, y: -y)
                    cg.draw(tile, in: CGRect(origin: .zero, size: source.size))
                    cg.restoreGState()
                }
            }
        }
    }
}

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
    var bubbleScale: CGFloat = 1
    var regions: FixedRegions?
    @State private var loadedPath = ""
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

    var body: some View {
        GeometryReader { box in
            let cached = Self.cache.object(forKey: path as NSString)
            let ready = loadedPath == path ? still : nil
            if let image = (motion == nil || loadedPath != path ? nil : frame) ?? ready ?? cached {
                let paint = Image(decorative: image, scale: 1)
                if cover {
                    paint.resizable().scaledToFill()
                        .frame(width: box.size.width, height: box.size.height).clipped()
                } else if let insets, insets.count == 4 {
                    let plan = (regions ?? FixedRegions()).layout(insets, width: sourceWidth, height: sourceHeight,
                                                                  unit: bubbleScale, target: box.size, image: image)
                    if plan.count >= 10 {
                        SliceImage(image: image, plan: plan, frame: bubbleScale == 0)
                    } else if bubbleScale > 0 {
                        let slice = BubbleSlices(edges: insets, source: CGSize(width: sourceWidth, height: sourceHeight),
                                                 pixels: CGSize(width: image.width, height: image.height), unit: bubbleScale)
                        Image(decorative: image, scale: slice.scale)
                            .resizable(capInsets: slice.caps, resizingMode: .stretch)
                            .frame(width: box.size.width, height: box.size.height)
                    }
                } else {
                    paint.resizable().frame(width: box.size.width, height: box.size.height)
                }
            }
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
        .onDisappear { still = nil; frame = nil }
        .task(id: phase == .background ? nil : path) {
            guard phase != .background else { still = nil; return }
            let image = await Self.load(path)
            if !Task.isCancelled { loadedPath = path; still = image }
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

/// Card outsets are layout points, independent of the source-pixel cuts.
struct FrameOutsets {
    private(set) var sides: [Int]
    private(set) var links: [Bool]

    init(_ values: [Int]?, legacy: Int?, links: [Bool]? = nil) {
        let fallback = Array(repeating: legacy ?? 16, count: 4)
        sides = (values.flatMap { $0.count == 4 ? $0 : nil } ?? fallback).map { min(48, max(0, $0)) }
        self.links = links.flatMap { $0.count == 2 ? $0 : nil } ?? [false, false]
        if self.links[0] { sides[1] = sides[3] }
        if self.links[1] { sides[2] = sides[0] }
    }

    init(style: Fields?) {
        self.init(style?["frame_outsets"] as? [Int], legacy: style?["frame_outset"] as? Int,
                  links: style?["frame_links"] as? [Bool])
    }

    mutating func setLink(_ axis: Int, enabled: Bool) {
        links[axis] = enabled
        let source = axis == 0 ? 3 : 0
        if enabled { sides[(source + 2) % 4] = sides[source] }
    }

    mutating func setSide(_ side: Int, value: Int) {
        sides[side] = min(48, max(0, value))
        if links[side.isMultiple(of: 2) ? 1 : 0] { sides[(side + 2) % 4] = sides[side] }
    }

    func write(to fields: inout Fields) {
        fields["frame_outsets"] = sides
        fields["frame_outset"] = sides.max()
        fields["frame_links"] = links
    }

    var overlay: EdgeInsets { insets { -$0 } }
    var clearance: EdgeInsets { insets { max(12, $0 + 4) } }

    private func insets(_ apply: (CGFloat) -> CGFloat) -> EdgeInsets {
        let v = sides.map { apply(CGFloat($0)) }
        return EdgeInsets(top: v[0], leading: v[3], bottom: v[2], trailing: v[1])
    }
}

struct Decoration: Decodable {
    let kind: String
    let base: Artwork
    let layers: [Artwork]
    let corner: Artwork?
    let canAnimate: Bool
    let insets, padding: [Int]?
    let fixedRegions: FixedRegions?
    let frameOutset: Int?
    let frameOutsets: [Int]?
    let bubbleScale: CGFloat?
    let textColor, linkColor: UInt32?
    let gradient: [UInt32]

    var minimum: CGSize {
        if let fixedRegions, let insets {
            return fixedRegions.minimum(insets, width: base.width, height: base.height, unit: bubbleScale ?? 1)
        }
        return Self.minimum(insets ?? [], unit: bubbleScale ?? 1)
    }
    static func minimum(_ cuts: [Int], unit: CGFloat) -> CGSize {
        guard cuts.count == 4 else { return .zero }
        return CGSize(width: ceil(CGFloat(cuts[3] + cuts[1]) * unit) + 2,
                      height: ceil(CGFloat(cuts[0] + cuts[2]) * unit) + 2)
    }

    static func margins(_ values: [Int], mine: Bool = true) -> EdgeInsets {
        guard values.count == 4 else { return .init(top: 8, leading: 12, bottom: 8, trailing: 12) }
        let p = values.map { CGFloat(min(128, max(0, $0))) }
        return EdgeInsets(top: p[0], leading: mine ? p[3] : p[1],
                          bottom: p[2], trailing: mine ? p[1] : p[3])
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
        let item = visible.flatMap { $0 == current ? value : model.files.cachedDecoration($0) }
        // Empty overlays still need a mounted task to load their first image.
        ZStack { content(item) }
            .task(id: visible) {
                guard let visible else { current = nil; value = nil; return }
                guard visible != current, let result = await model.files.decoration(visible), !Task.isCancelled else { return }
                current = visible
                value = result
            }
            .task(id: animate && item?.canAnimate == true ? visible : nil) {
                guard animate, item?.canAnimate == true, var next = visible else { return }
                next.motion = true
                guard let result = await model.files.decoration(next), !Task.isCancelled else { return }
                current = visible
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
    var natural = false
    var insets: [Int]?
    var bubbleScale: CGFloat = 1
    var regions: FixedRegions?

    var body: some View {
        GeometryReader { box in
            ThemeArtwork(path: art.path, animation: model.theme.animations ? art.motion : nil,
                         looping: art.looping, cover: cover, insets: insets,
                         sourceWidth: art.width, sourceHeight: art.height, bubbleScale: bubbleScale, regions: regions)
                .scaleEffect(natural || insets != nil ? 1 : art.scale)
                .offset(x: natural || insets != nil ? 0 : box.size.width * art.dx,
                        y: natural || insets != nil ? 0 : box.size.height * art.dy)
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
        guard hex.utf8.count == 9 else { return .artwork(rgb) }
        guard let alpha = UInt8(hex.suffix(2), radix: 16) else { return nil }
        return .artwork(rgb).opacity(Double(alpha) / 255)
    }
}

struct TitleText: View {
    let value: String
    let ink: Color
    let surface: Color
    var limit: CGFloat
    var skin: Decoration?
    var draftPath: String?
    var draftOpacity: Double = 1

    var body: some View {
        Glyphs.label(value).font(.caption2.weight(.semibold)).lineLimit(1)
            .foregroundStyle(ink)
            .padding(.horizontal, 3).padding(.vertical, 1)
            .frame(maxWidth: limit)
            .fixedSize(horizontal: true, vertical: true)
            .background {
                surface
                if let draftPath {
                    ThemeArtwork(path: draftPath, cover: false).opacity(draftOpacity)
                } else if let skin {
                    if !skin.gradient.isEmpty {
                        LinearGradient(colors: skin.gradient.map(Color.artwork), startPoint: .leading, endPoint: .trailing)
                    }
                    ArtworkView(art: skin.base)
                }
            }
            .clipShape(.rect(cornerRadius: 4))
    }
}

struct TitlePlate: View {
    let item: Equipment.Item
    var limit: CGFloat = 192
    static let maxHeight: CGFloat = 19

    var body: some View {
        DecorationReader(key: item.art) { skin in
            if item.imageOnly == true {
                if let art = skin?.base {
                    let width = min(limit, Self.maxHeight * art.ratio)
                    ArtworkView(art: art, natural: true)
                        .frame(width: width, height: width / art.ratio)
                } else {
                    Color.clear.frame(width: 0, height: Self.maxHeight)
                }
            } else {
                let ink = Color.titleInk(item.color) ?? skin?.textColor.map(Color.artwork) ?? .iris
                TitleText(value: item.text ?? "", ink: ink,
                          surface: Color.titleInk(item.backgroundColor) ?? ink.titleSurface, limit: limit, skin: skin)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("头衔 " + (item.text ?? ""))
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
                .padding(skin.map { Decoration.margins($0.padding ?? [], mine: mine) } ?? EdgeInsets(top: forum ? 2 : 8, leading: forum ? 0 : 12,
                                                    bottom: forum ? 2 : 8, trailing: forum ? 0 : 12))
                .frame(minWidth: skin?.minimum.width, maxWidth: forum ? .infinity : nil,
                       minHeight: skin?.minimum.height, alignment: .topLeading)
                .background {
                    if let skin {
                        ArtworkView(art: skin.base, insets: skin.insets, bubbleScale: skin.bubbleScale ?? 1, regions: skin.fixedRegions)
                            .scaleEffect(x: mine ? 1 : -1, y: 1)
                    } else if !forum {
                        Color.white
                            .clipShape(.rect(topLeadingRadius: 16, bottomLeadingRadius: mine ? 16 : 5,
                                             bottomTrailingRadius: mine ? 5 : 16, topTrailingRadius: 16))
                    }
                }
                .overlay(alignment: mine ? .topTrailing : .topLeading) {
                    if let ornament = skin?.corner {
                        let width = min(82, 30 * ornament.ratio)
                        ArtworkView(art: ornament, allowOverflow: true)
                            .frame(width: width, height: width / ornament.ratio)
                            .scaleEffect(x: mine ? 1 : -1, y: 1).offset(x: mine ? 6 : -6, y: -7)
                    }
                }
        }
    }
}
