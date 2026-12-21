import SwiftUI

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

    var body: some View {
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
                    ForEach(0..<8, id: \.self) { pass in guide(pass, in: size, scale: max(0.001, scale), edges: edges) }
                }
                .frame(width: size.width, height: size.height)
                .position(x: proxy.size.width / 2, y: proxy.size.height / 2)
            }.frame(height: 204).padding(14)
            HStack {
                Text("拉伸预览").font(.subheadline)
                Spacer()
                Button(long ? "短消息" : "长消息") { long.toggle() }.buttonStyle(.borderless)
            }
            let options = Entry.parse(style)
            let padding = options?["padding"] as? [Int] ?? []
            Text(long ? "周末联赛开始报名啦，今晚八点在主频道集合！" : "一起出发吧！")
                .foregroundStyle(Color.titleInk(options?["text_color"] as? String) ?? .primary)
                .padding(Decoration.margins(padding))
                .background {
                    ThemeArtwork(path: path, cover: false, insets: edges, sourceWidth: width, sourceHeight: height).opacity(opacity)
                }
        }
    }
}
