import AppKit
import SwiftUI

extension Color {
    static let iris = Color(red: 0.30, green: 0.35, blue: 0.88)
    static let ink = Color(red: 0.10, green: 0.14, blue: 0.28)
    static let leaf = Color(red: 0.10, green: 0.65, blue: 0.48)
}

struct Bird: View {
    static let image: NSImage = {
        guard let path = Bundle.main.url(forResource: "rble", withExtension: "svg"),
              let image = NSImage(contentsOf: path) else { return NSImage() }
        return image
    }()
    var body: some View {
        Image(nsImage: Self.image).resizable().scaledToFit().accessibilityHidden(true)
    }
}

// Rasterize complete Unicode clusters using the same embedded COLR font as
// Windows. Retain the original string as the accessibility value.
enum EmojiArt {
    private static let cache: NSCache<NSString, NSImage> = {
        let cache = NSCache<NSString, NSImage>()
        cache.totalCostLimit = 2 * 1024 * 1024
        cache.countLimit = 128
        return cache
    }()
    static func discard() {
        cache.removeAllObjects()
        rble_discard_images()
    }
    static func image(_ cluster: Character, size: CGFloat) -> NSImage? {
        guard cluster.unicodeScalars.contains(where: { $0.properties.isEmoji }),
              cluster.unicodeScalars.count > 1 || cluster.unicodeScalars.first?.properties.isEmojiPresentation == true else { return nil }
        let key = "\(size):\(cluster)" as NSString
        if let image = cache.object(forKey: key) { return image }
        let side = min(128, max(16, Int(ceil(size * 2))))
        var pixels = Data(count: side * side * 4)
        let bytes = Array(String(cluster).utf8)
        let found = pixels.withUnsafeMutableBytes { output in
            bytes.withUnsafeBufferPointer { input in
                guard let start = input.baseAddress,
                      let target = output.bindMemory(to: UInt8.self).baseAddress else { return false }
                return rble_emoji(start, input.count, side, target, output.count)
            }
        }
        guard found, let provider = CGDataProvider(data: pixels as CFData),
              let image = CGImage(width: side, height: side, bitsPerComponent: 8, bitsPerPixel: 32,
                                  bytesPerRow: side * 4, space: CGColorSpaceCreateDeviceRGB(),
                                  bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue),
                                  provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent) else { return nil }
        let value = NSImage(cgImage: image, size: CGSize(width: size, height: size))
        cache.setObject(value, forKey: key, cost: pixels.count)
        return value
    }
}

struct EmojiText: View {
    let value: String
    let size: CGFloat
    init(_ value: String, size: CGFloat = 16) {
        self.value = value
        self.size = size
    }
    private var text: Text {
        var result = Text(verbatim: "")
        var plain = ""
        for c in value {
            if let image = EmojiArt.image(c, size: size) {
                let glyph = Text(Image(nsImage: image)).baselineOffset(-size * 0.19)
                result = Text("\(result)\(plain)\(glyph)")
                plain = ""
            } else { plain.append(c) }
        }
        return Text("\(result)\(plain)")
    }
    var body: some View { text.accessibilityLabel(value) }
}

struct Avatar: View {
    let name: String
    var size: CGFloat = 42
    var speaking = false
    private var color: Color {
        let colors: [Color] = [.iris, .indigo, .teal, .purple, .pink, .orange]
        let hash = name.unicodeScalars.reduce(UInt32(0)) { ($0 &* 31) &+ $1.value }
        return colors[Int(hash) % colors.count]
    }
    var body: some View {
        Circle().fill(color.opacity(0.15))
            .overlay {
                EmojiText(String(name.prefix(1)).uppercased(), size: size * 0.6)
                    .font(.system(size: size * 0.42, weight: .bold, design: .rounded)).foregroundStyle(color)
            }
            .overlay { if speaking { Circle().stroke(Color.leaf, lineWidth: 3).padding(-3) } }
            .frame(width: size, height: size)
    }
}

struct Brand: View {
    var body: some View {
        HStack(spacing: 8) {
            ZStack {
                RoundedRectangle(cornerRadius: 10).fill(Color.iris)
                HStack(spacing: 3) {
                    ForEach([10, 19, 14, 7], id: \.self) { h in
                        Capsule().fill(.white).frame(width: 3, height: CGFloat(h))
                    }
                }
            }.frame(width: 32, height: 32)
            Text("Rble").font(.system(size: 24, weight: .bold, design: .rounded)).tracking(-0.8)
        }
    }
}

struct Soundscape: View {
    var body: some View {
        ZStack {
            LinearGradient(colors: [Color(red: 0.88, green: 0.91, blue: 1),
                                    Color(red: 0.77, green: 0.83, blue: 1),
                                    Color(red: 0.78, green: 0.94, blue: 0.98)],
                           startPoint: .topLeading, endPoint: .bottomTrailing)
            Canvas { ctx, s in
                let center = CGPoint(x: s.width * 0.5, y: s.height * 0.48)
                for i in 0..<4 {
                    let r = s.width * (0.27 + 0.115 * CGFloat(i))
                    let rect = CGRect(x: center.x - r, y: center.y - r, width: 2*r, height: 2*r)
                    ctx.stroke(Path(ellipseIn: rect), with: .color(.white.opacity(0.6 - Double(i)*0.1)), lineWidth: 1.4)
                }
                for layer in 0..<3 {
                    var wave = Path()
                    let h = s.height * (0.80 + CGFloat(layer)*0.073)
                    wave.move(to: CGPoint(x: 0, y: h))
                    wave.addCurve(to: CGPoint(x: s.width, y: h-30),
                                  control1: CGPoint(x: s.width*0.42, y: h+100),
                                  control2: CGPoint(x: s.width*0.60, y: h-98))
                    wave.addLine(to: CGPoint(x: s.width, y: s.height))
                    wave.addLine(to: CGPoint(x: 0, y: s.height))
                    wave.closeSubpath()
                    ctx.fill(wave, with: .color(.white.opacity(0.25)))
                }
            }
            GeometryReader { geo in
                let w = geo.size.width
                let h = geo.size.height
                Ellipse().fill(Color.iris.opacity(0.12))
                    .frame(width: w*0.43, height: 17).position(x: w*0.50, y: h*0.48 + w*0.30)
                Bird().frame(width: w*0.74).position(x: w*0.50, y: h*0.48)
                Image(systemName: "sparkle").font(.system(size: 27)).foregroundStyle(.white)
                    .position(x: w*0.23, y: h*0.33)
                Image(systemName: "sparkle").font(.system(size: 18)).foregroundStyle(.white)
                    .position(x: w*0.81, y: h*0.58)
                Image(systemName: "music.note").font(.system(size: 32, weight: .bold)).foregroundStyle(Color.iris)
                    .rotationEffect(.degrees(12)).position(x: w*0.81, y: h*0.30)
            }
        }
        .overlay(alignment: .topLeading) { Brand().foregroundStyle(Color.ink).padding(.leading, 32).padding(.top, 44) }
        .clipped()
    }
}

struct Banner: View {
    let model: Model
    var body: some View {
        if !model.message.isEmpty {
            HStack(spacing: 8) {
                Image(systemName: model.failed ? "exclamationmark.circle" : "checkmark.circle")
                Text(model.message).font(.callout).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
                Button { model.message = "" } label: { Image(systemName: "xmark") }
                    .buttonStyle(.plain).help("关闭")
            }
            .foregroundStyle(model.failed ? Color.red : .leaf).padding(12)
            .background((model.failed ? Color.red : .leaf).opacity(0.08), in: .rect(cornerRadius: 12))
        }
    }
}
