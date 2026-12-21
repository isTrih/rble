import SwiftUI

/// A square in source pixels. The editor and the Rust renderer use one
/// 16-unit glyph as their reference, independent of the four stretch lines.
struct BubbleGuide: Equatable {
    let x, y, size: Int
    var fields: [String: Int] { ["x": x, "y": y, "size": size] }

    static func centered(_ w: Int, _ h: Int) -> Self {
        let n = max(1, min(w, h) * 2 / 5)
        return Self(x: (w - n) / 2, y: (h - n) / 2, size: n)
    }

    static func read(_ fields: Fields?, width w: Int, height h: Int) -> Self? {
        guard let box = fields?["text_box"] as? [String: Int], let x = box["x"], let y = box["y"],
              let n = box["size"], n > 0, n <= min(w, h), x >= 0, y >= 0, x <= w - n, y <= h - n else { return nil }
        return Self(x: x, y: y, size: n)
    }

    func layout(width w: Int, height h: Int) -> (padding: [Int], unit: CGFloat) {
        let unit = min(16 / CGFloat(size), 128 / CGFloat(w), 96 / CGFloat(h))
        let edges = [y, w - x - size, h - y - size, x]
        return (edges.map { Int((CGFloat($0) * unit).rounded()) }, unit)
    }

    func moved(_ dx: Int, _ dy: Int, resize: Bool, width w: Int, height h: Int) -> Self {
        if resize {
            return Self(x: x, y: y, size: max(1, min(w - x, h - y, size + (dx + dy) / 2)))
        }
        return Self(x: min(w - size, max(0, x + dx)), y: min(h - size, max(0, y + dy)), size: size)
    }
}

/// Insets always refer to the original image, in top, right, bottom, left order.
/// The handles and the bitmap share one fitted rectangle, including on wide artwork.
struct SliceEditor: View {
    let path: String
    let width: Int
    let height: Int
    @Binding var style: String
    var opacity = 1.0
    @State private var dragging: Int?
    @State private var initial = 0
    @State private var long = true
    @State private var mine = true
    @State private var origin: BubbleGuide?

    static func fitted(_ values: [Int], width: Int, height: Int) -> [Int] {
        guard values.count == 4, values.allSatisfy({ (0...8191).contains($0) }) else { return [0, 0, 0, 0] }
        var result = values
        for (index, span) in [height, width].enumerated() where values[index] + values[index + 2] >= span {
            result[index] = span / 4
            result[index + 2] = span / 4
        }
        return result
    }

    private var edges: [Int] {
        Self.fitted(Entry.parse(style)?["insets"] as? [Int] ?? [], width: width, height: height)
    }

    private func change(_ index: Int, to value: Int) {
        var next = edges
        let span = index.isMultiple(of: 2) ? height : width
        let limit = max(0, span - next[(index + 2) % 4] - 1)
        next[index] = min(limit, max(0, value))
        guard next != edges, var fields = Entry.parse(style) else { return }
        fields["insets"] = next
        style = Entry(raw: ["style": fields]).json("style")
    }

    private func guide(_ pass: Int, in size: CGSize, scale: CGFloat, edges: [Int]) -> some View {
        let index = pass % 4
        let grip = pass >= 4
        let horizontal = index.isMultiple(of: 2)
        let reverse = index == 1 || index == 2
        let value = edges[index]
        let inset = CGFloat(value) * scale
        let position = reverse ? (horizontal ? size.height : size.width) - inset : inset
        let selected = dragging == index
        let fraction: CGFloat = grip ? (index < 2 ? 0.34 : 0.66) : 0.5
        let x = horizontal ? size.width * fraction : position
        let y = horizontal ? position : size.height * fraction
        let ink = selected ? Color.leaf : Color.iris
        return ZStack {
            if grip {
                Capsule().fill(.white)
                    .overlay(Capsule().stroke(ink, lineWidth: 2))
                    .frame(width: horizontal ? 27 : 10, height: horizontal ? 10 : 27)
            } else {
                Rectangle().fill(ink).frame(width: horizontal ? size.width : 2, height: horizontal ? 2 : size.height)
            }
        }
        .frame(width: horizontal ? (grip ? 36 : size.width) : 26,
               height: horizontal ? 26 : (grip ? 36 : size.height))
        .contentShape(.rect)
        .accessibilityElement()
        .accessibilityHidden(grip)
        .accessibilityLabel(["上边距", "右边距", "下边距", "左边距"][index])
        .accessibilityValue("\(value) 像素")
        .accessibilityAdjustableAction { direction in change(index, to: value + (direction == .increment ? 1 : -1)) }
        .highPriorityGesture(DragGesture(minimumDistance: 0, coordinateSpace: .global)
            .onChanged { event in
                if dragging != index {
                    initial = value
                    dragging = index
                }
                let offset = horizontal ? event.translation.height : event.translation.width
                change(index, to: initial + Int((offset / scale).rounded()) * (reverse ? -1 : 1))
            }.onEnded { _ in dragging = nil })
        .position(x: x, y: y)
    }

    private func put(_ guide: BubbleGuide) {
        guard var fields = Entry.parse(style) else { return }
        fields["text_box"] = guide.fields
        style = Entry(raw: ["style": fields]).json("style")
    }

    private func drag(_ guide: BubbleGuide, resize: Bool, scale: CGFloat) -> some Gesture {
        DragGesture(minimumDistance: 1, coordinateSpace: .global)
            .onChanged { value in
                if origin == nil { origin = guide }
                let x = Int((value.translation.width / scale).rounded())
                let y = Int((value.translation.height / scale).rounded())
                if let origin { put(origin.moved(x, y, resize: resize, width: width, height: height)) }
            }
            .onEnded { _ in origin = nil }
    }

    private func glyph(_ value: BubbleGuide, scale: CGFloat) -> some View {
        let side = CGFloat(value.size) * scale
        return Text("字").font(.system(size: side * 0.94, weight: .medium))
            .foregroundStyle(Color.titleInk(Entry.parse(style)?["text_color"] as? String) ?? .primary)
            .frame(width: side, height: side)
            .background(Color.leaf.opacity(0.13))
            .overlay { RoundedRectangle(cornerRadius: 4).stroke(Color.leaf) }
            .contentShape(.rect)
            .highPriorityGesture(drag(value, resize: false, scale: scale))
            .accessibilityLabel("文字起点")
            .overlay(alignment: .bottomTrailing) {
                Circle().fill(Color.leaf).stroke(.white, lineWidth: 2).frame(width: 16, height: 16)
                    .frame(width: 32, height: 32).contentShape(.rect)
                    .highPriorityGesture(drag(value, resize: true, scale: scale))
                    .accessibilityLabel("缩放字框")
                    .accessibilityAdjustableAction { step in
                        let d = step == .increment ? 1 : -1
                        put(value.moved(d, d, resize: true, width: width, height: height))
                    }.offset(x: 16, y: 16)
            }
            .offset(x: CGFloat(value.x) * scale, y: CGFloat(value.y) * scale)
    }

    private func preview(_ fields: Fields?, _ edges: [Int], _ value: BubbleGuide?) -> some View {
        let layout = value?.layout(width: width, height: height)
        let legacyScale = min(1, 128 / CGFloat(max(1, edges[3] + edges[1])), 96 / CGFloat(max(1, edges[0] + edges[2])))
        let unit = layout?.unit ?? legacyScale
        let padding = layout?.padding ?? (fields?["padding"] as? [Int] ?? [])
        let minSize = Decoration.minimum(edges, unit: unit)
        return VStack(alignment: .leading, spacing: 1) {
            Text(long ? "周末联赛开始报名啦，今晚八点在主频道集合！" : "字")
                .foregroundStyle(Color.titleInk(fields?["text_color"] as? String) ?? .primary)
            if long {
                Text("查看活动详情").underline().foregroundStyle(Color.titleInk(fields?["link_color"] as? String) ?? .iris)
            }
        }
        .padding(Decoration.margins(padding, mine: mine))
        .frame(minWidth: minSize.width, minHeight: minSize.height, alignment: .topLeading)
        .background {
            ThemeArtwork(path: path, cover: false, insets: edges, sourceWidth: width, sourceHeight: height,
                         bubbleScale: unit).opacity(opacity).scaleEffect(x: mine ? 1 : -1, y: 1)
        }
        .frame(maxWidth: .infinity, alignment: mine ? .trailing : .leading)
    }

    var body: some View {
        let fields = Entry.parse(style)
        let stored = BubbleGuide.read(fields, width: width, height: height)
        let reference = stored ?? .centered(width, height)
        let edges = self.edges
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("九宫格气泡").font(.headline)
                Spacer()
                Text(edges.map(String.init).joined(separator: " · ") + " px").font(.caption.monospacedDigit())
                    .foregroundStyle(.secondary).accessibilityLabel("上、右、下、左边距")
            }
            GeometryReader { proxy in
                let scale = min(proxy.size.width / CGFloat(width), proxy.size.height / CGFloat(height))
                let size = CGSize(width: CGFloat(width) * scale, height: CGFloat(height) * scale)
                ZStack(alignment: .topLeading) {
                    ThemeArtwork(path: path, cover: false).background(Color.iris.opacity(0.07))
                    Rectangle().fill(Color.iris.opacity(0.13))
                        .frame(width: max(0, size.width - CGFloat(edges[1] + edges[3]) * scale),
                               height: max(0, size.height - CGFloat(edges[0] + edges[2]) * scale))
                        .offset(x: CGFloat(edges[3]) * scale, y: CGFloat(edges[0]) * scale)
                    // Hit-test both grips above the full lines when the center is one pixel wide.
                    ForEach(0..<4, id: \.self) { pass in guide(pass, in: size, scale: max(0.001, scale), edges: edges) }
                    glyph(reference, scale: max(0.001, scale))
                    ForEach(4..<8, id: \.self) { pass in guide(pass, in: size, scale: max(0.001, scale), edges: edges) }
                }
                .frame(width: size.width, height: size.height)
                .position(x: proxy.size.width / 2, y: proxy.size.height / 2)
            }.frame(height: 204).padding(14)
            HStack {
                Text("拖动「字」定位，拖绿点缩放").font(.caption).foregroundStyle(.secondary)
                Spacer()
                Button(stored == nil ? "启用字框" : "重置字框") { put(.centered(width, height)) }.buttonStyle(.borderless)
            }
            HStack {
                Picker("视角", selection: $mine) {
                    Text("本人").tag(true)
                    Text("他人").tag(false)
                }.pickerStyle(.segmented)
                Button(long ? "单字" : "长消息") { long.toggle() }.buttonStyle(.borderless)
            }
            preview(fields, edges, stored)
        }
    }
}
