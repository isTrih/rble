import SwiftUI

extension Color {
    static let iris = Color(red: 0.14, green: 0.43, blue: 0.68)
    static let leaf = Color(red: 0.03, green: 0.44, blue: 0.33)
    static let softIris = Color.iris.opacity(0.10)
}

struct Bird: View {
    let size: CGFloat
    var body: some View {
        Image("Bird").resizable().scaledToFit().frame(width: size, height: size)
            .accessibilityHidden(true)
    }
}

struct NoticeLayer: View {
    @Environment(Model.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduce
    var body: some View {
        Group {
            if !model.message.isEmpty && !model.protected {
                Notice(text: model.message, failed: model.failed) { model.clearMessage() }
                    .id(model.message)
                    .transition(reduce ? .opacity : .move(edge: .top).combined(with: .opacity))
                    .task(id: model.message) {
                        let text = model.message
                        UIAccessibility.post(notification: .announcement, argument: text)
                        try? await Task.sleep(for: .seconds(model.failed ? 5 : 3))
                        if !Task.isCancelled && model.message == text { model.clearMessage() }
                    }
                    .gesture(DragGesture(minimumDistance: 14).onEnded { gesture in
                        if gesture.translation.height < -18 { model.clearMessage() }
                    })
            }
        }
        .animation(reduce ? nil : .snappy(duration: 0.24), value: model.message)
    }
}

struct Notice: View {
    let text: String
    let failed: Bool
    let close: () -> Void
    var body: some View {
        HStack {
            Image(systemName: failed ? "exclamationmark.circle.fill" : "checkmark.circle.fill")
            Text(text).font(.subheadline).frame(maxWidth: .infinity, alignment: .leading)
            Button("关闭", systemImage: "xmark", action: close)
                .labelStyle(.iconOnly).frame(width: 44, height: 44)
        }
        .padding(.leading, 14)
        .foregroundStyle(failed ? Color.red : .leaf)
        .padding(.vertical, 4)
        .background(.regularMaterial, in: .rect(cornerRadius: 19))
        .shadow(color: .black.opacity(0.14), radius: 12, y: 5)
        .padding(.horizontal).padding(.top, 8)
    }
}

enum Glyphs {
    private static let cache: NSCache<NSString, UIImage> = {
        let c = NSCache<NSString, UIImage>()
        c.totalCostLimit = 4 * 1024 * 1024
        return c
    }()

    static func clear() {
        cache.removeAllObjects()
        ThemeArtwork.clear()
        rble_discard_images()
    }

    static func image(_ text: String) -> UIImage? {
        let key = text as NSString
        if let image = cache.object(forKey: key) { return image }
        let side = 64
        var data = Data(count: side * side * 4)
        let bytes = Array(text.utf8)
        let rendered = data.withUnsafeMutableBytes { buffer -> Bool in
            guard let address = buffer.bindMemory(to: UInt8.self).baseAddress else { return false }
            return rble_emoji(bytes, bytes.count, side, address, buffer.count)
        }
        guard rendered, let provider = CGDataProvider(data: data as CFData),
              let frame = CGImage(width: side, height: side, bitsPerComponent: 8,
                                  bitsPerPixel: 32, bytesPerRow: side * 4,
                                  space: CGColorSpaceCreateDeviceRGB(),
                                  bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue),
                                  provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent) else { return nil }
        let result = UIImage(cgImage: frame, scale: 3, orientation: .up).withRenderingMode(.alwaysOriginal)
        cache.setObject(result, forKey: key, cost: data.count)
        return result
    }

    static func label(_ value: String) -> Text {
        var result = Text("")
        var pending = ""
        for ch in value {
            if ch.unicodeScalars.contains(where: { $0.properties.isEmojiPresentation || $0.value == 0xFE0F }),
               let image = image(String(ch)) {
                // Inline image attachments sit on the baseline by default.
                // Centre the visible artwork with the adjacent letterforms.
                let glyph = Text(Image(uiImage: image)).baselineOffset(-image.size.height * 0.20)
                result = Text("\(result)\(pending)\(glyph)")
                pending = ""
            } else { pending.append(ch) }
        }
        return Text("\(result)\(pending)")
    }
}

struct Nameplate: View {
    let equipment: Equipment?
    var body: some View {
        if let equipment {
            let badges = equipment.badges
            if equipment.nameplate != nil || !badges.isEmpty {
                HStack(alignment: .center, spacing: 2) {
                    ForEach(equipment.titles.prefix(2)) { title in
                        TitlePlate(item: title, limit: 88)
                    }
                    if equipment.titles.count > 2 { Text("+\(equipment.titles.count - 2)").fixedSize() }
                    if let first = badges.first?.text {
                        HStack(spacing: 3) {
                            Emblem(key: badges.first?.art)
                            Glyphs.label(first)
                            if badges.count > 1 { Text("+\(badges.count - 1)").fixedSize() }
                        }
                        .foregroundStyle(Color.leaf)
                        .accessibilityElement(children: .ignore)
                        .accessibilityLabel("徽章 " + badges.compactMap(\.text).joined(separator: "、"))
                    }
                }
                .lineLimit(1).font(.caption)
            }
        }
    }
}

struct Avatar: View {
    let name: String
    var talking = false
    var size: CGFloat = 42
    var asset: Int64?
    var equipment: Equipment?
    var recipient: Int64?
    var onOpen: (() -> Void)?
    @Environment(Model.self) private var model

    var body: some View {
        if let recipient, recipient > 0, recipient != model.account?.id {
            Button {
                onOpen?()
                model.recipients.start(recipient)
            } label: { image.contentShape(Circle()) }
            .buttonStyle(.plain).accessibilityLabel("与\(name)私聊")
        } else { image }
    }

    private var image: some View {
        Glyphs.label(String(name.prefix(1)))
            .font(.system(size: size * 0.43, weight: .semibold))
            .foregroundStyle(talking ? Color.leaf : .iris)
            .frame(width: size, height: size)
            .background((talking ? Color.leaf : .iris).opacity(0.12), in: .circle)
            .overlay {
                if let key = equipment?.avatar?.first?.art ?? asset.map({ DecorationKey(assetId: $0, revision: 0) }) {
                    DecorationReader(key: key) { skin in
                        if let skin {
                            ArtworkView(art: skin.base, cover: true).frame(width: size, height: size).clipShape(.circle)
                        }
                    }
                }
            }
            .overlay {
                if let key = equipment?.avatarFrame?.first?.art {
                    DecorationReader(key: key) { skin in
                        if let skin {
                            ZStack {
                                ArtworkView(art: skin.base, allowOverflow: true).aspectRatio(skin.base.ratio, contentMode: .fit)
                                ForEach(Array(skin.layers.enumerated()), id: \.offset) { _, image in
                                    ArtworkView(art: image, allowOverflow: true).aspectRatio(image.ratio, contentMode: .fit)
                                }
                            }.frame(width: size * 1.38, height: size * 1.38)
                        }
                    }
                }
            }
            .overlay(Circle().strokeBorder(talking ? Color.leaf : .clear, lineWidth: 2))
            .accessibilityHidden(true)
    }
}

struct About: View {
    @Environment(\.dismiss) private var dismiss
    var body: some View {
        NavigationStack {
            List {
                Section {
                    VStack(spacing: 6) {
                        Bird(size: 115)
                        Text("Rble").font(.largeTitle.bold())
                        Text(Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "")
                            .font(.footnote).foregroundStyle(.secondary)
                    }.frame(maxWidth: .infinity).listRowBackground(Color.clear)
                }
                Section {
                    if let url = URL(string: "https://istrih.github.io/rble-docs/documentation/using/privacy/") {
                        Link("隐私与数据使用", destination: url)
                    }
                    if let url = URL(string: "https://github.com/isTrih") {
                        Link("三氢 @istrih", destination: url)
                    }
                    if let url = URL(string: "https://github.com/isTrih/rble") {
                        Link("github.com/isTrih/rble", destination: url)
                    }
                }
                Section("致谢") {
                    if let url = URL(string: "https://github.com/microsoft/fluentui-emoji") {
                        Link("Fluent Emoji · MIT", destination: url)
                    }
                    if let url = URL(string: "https://openmoji.org/") {
                        Link("OpenMoji · CC BY-SA 4.0", destination: url)
                    }
                    Text("IP 地址位置数据由纯真 CZ88 提供支持").font(.footnote)
                    NavigationLink("开源许可") { Licenses() }
                }
            }
            .navigationTitle("关于").navigationBarTitleDisplayMode(.inline)
            .toolbar { Button("完成") { dismiss() } }
        }
    }
}

private struct Licenses: View {
    @State private var text = ""
    var body: some View {
        ScrollView {
            Text(verbatim: text).font(.caption).textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading).padding()
        }
        .navigationTitle("开源许可")
        .task {
            text = [("LICENSE", nil), ("LICENSE", "txt"), ("Third-Party", "txt")].compactMap { name, ext in
                guard let url = Bundle.main.url(forResource: name, withExtension: ext) else { return nil }
                return try? String(contentsOf: url, encoding: .utf8)
            }.joined(separator: "\n\n")
        }
    }
}
