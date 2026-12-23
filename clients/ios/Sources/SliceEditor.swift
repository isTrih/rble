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
    var profile = false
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
        let defaults = Array(repeating: min(width, height) / 8, count: 4)
        return Self.fitted(Entry.parse(style)?["insets"] as? [Int] ?? defaults, width: width, height: height)
    }

    private var regions: FixedRegions { .read(Entry.parse(style)) }

    private func update(_ key: String, _ value: Any) {
        guard var fields = Entry.parse(style) else { return }
        fields[key] = value
        // An implicit frame inset becomes explicit the first time the user edits it.
        if fields["insets"] == nil { fields["insets"] = edges }
        style = Entry(raw: ["style": fields]).json("style")
    }

    private func canLock(_ side: Int, _ cuts: [Int]) -> Bool {
        let span = side.isMultiple(of: 2) ? width - cuts[3] - cuts[1] : height - cuts[0] - cuts[2]
        return cuts[side] > 0 && span >= 3
    }

    private func switches(_ regions: FixedRegions) -> some View {
        let titles = ["左上", "顶部", "右上", "左侧", "固定区", "右侧", "左下", "底部", "右下"]
        let sides = [0, 0, 1, 3, 0, 1, 3, 2, 2]
        return Grid(horizontalSpacing: 6, verticalSpacing: 6) {
            ForEach(0..<3, id: \.self) { row in
                GridRow {
                    ForEach(0..<3, id: \.self) { column in
                        let n = row * 3 + column
                        let side = sides[n]
                        let corner = n.isMultiple(of: 2)
                        let on = corner ? regions.corners[side] : regions.edges[side] != nil
                        if n == 4 {
                            Text(titles[n]).font(.footnote).foregroundStyle(.secondary)
                        } else {
                            Button {
                                var next = regions
                                if corner { next.corners[side].toggle() }
                                else { next.edges[side] = on ? nil : [300, 700] }
                                update("fixed_regions", next.fields)
                            } label: {
                                HStack(spacing: 4) {
                                    Image(systemName: on ? "lock.fill" : "lock.open")
                                    Text(titles[n])
                                }.font(.caption.weight(.medium)).frame(maxWidth: .infinity, minHeight: 37)
                                    .foregroundStyle(on ? Color.iris : .secondary)
                                    .background(on ? Color.softIris : Color(uiColor: .secondarySystemBackground),
                                                in: .rect(cornerRadius: 10))
                            }.buttonStyle(.plain).disabled(!corner && !on && !canLock(side, edges))
                                .accessibilityValue(on ? "固定" : "拉伸")
                        }
                    }
                }
            }
        }
    }

    private func handles(_ i: Int, _ pair: [Int], scale: CGFloat, cuts: [Int]) -> some View {
        let horizontal = i.isMultiple(of: 2)
        let start = horizontal ? cuts[3] : cuts[0]
        let span = horizontal ? width - cuts[3] - cuts[1] : height - cuts[0] - cuts[2]
        let length = CGFloat(max(1, span)) * scale
        let cross = (i == 1 ? CGFloat(width) : i == 2 ? CGFloat(height) : 0) * scale
            + CGFloat(cuts[i]) * scale * ((i == 1 || i == 2) ? -0.5 : 0.5)
        let low = CGFloat(start) * scale + length * CGFloat(pair[0]) / 1000
        let high = CGFloat(start) * scale + length * CGFloat(pair[1]) / 1000
        return ZStack(alignment: .topLeading) {
            Capsule().fill(.orange)
                .frame(width: horizontal ? high - low : 3, height: horizontal ? 3 : high - low)
                .position(x: horizontal ? (low + high) / 2 : cross, y: horizontal ? cross : (low + high) / 2)
            ForEach(0..<2, id: \.self) { end in
                let at = end == 0 ? low : high
                let index = 4 + i * 2 + end
                Circle().fill(.orange).stroke(.white, lineWidth: 2)
                    .frame(width: 14, height: 14).frame(width: 28, height: 28)
                    .contentShape(.rect)
                    .accessibilityLabel(["上边", "右边", "下边", "左边"][i] + (end == 0 ? "固定起点" : "固定终点"))
                    .highPriorityGesture(DragGesture(minimumDistance: 0, coordinateSpace: .global)
                        .onChanged { drag in
                            if dragging != index { dragging = index; initial = pair[end] }
                            let offset = horizontal ? drag.translation.width : drag.translation.height
                            let value = initial + Int((offset * 1000 / max(length, 1)).rounded())
                            var next = regions
                            var edge = pair
                            edge[end] = end == 0 ? min(pair[1] - 1, max(1, value)) : max(pair[0] + 1, min(999, value))
                            next.edges[i] = edge
                            update("fixed_regions", next.fields)
                        }.onEnded { _ in dragging = nil })
                    .position(x: horizontal ? at : cross, y: horizontal ? cross : at)
            }
        }.frame(width: CGFloat(width) * scale, height: CGFloat(height) * scale)
    }

    private func editOutsets(_ edit: (inout FrameOutsets) -> Void) {
        guard var fields = Entry.parse(style) else { return }
        var frame = FrameOutsets(style: fields)
        edit(&frame)
        frame.write(to: &fields)
        style = Entry(raw: ["style": fields]).json("style")
    }

    private func framePreview(_ fields: Fields?, _ cuts: [Int]) -> some View {
        let frame = FrameOutsets(style: fields)
        let labels = ["上", "右", "下", "左"]
        return VStack(spacing: 10) {
            HStack {
                Text("边框外扩").font(.subheadline.bold())
                Spacer()
                ForEach(0..<2, id: \.self) { axis in
                    Toggle(axis == 0 ? "左右联动" : "上下联动", isOn: Binding(
                        get: { frame.links[axis] },
                        set: { enabled in editOutsets { $0.setLink(axis, enabled: enabled) } }
                    )).toggleStyle(.button).font(.caption.weight(.medium))
                }
            }
            ForEach([0, 2, 3, 1], id: \.self) { side in
                let amount = Binding(get: { frame.sides[side] }, set: { value in
                    editOutsets { $0.setSide(side, value: value) }
                })
                HStack {
                    Text(labels[side])
                    Slider(value: Binding(get: { Double(amount.wrappedValue) }, set: { amount.wrappedValue = Int($0) }),
                           in: 0...48, step: 1).accessibilityLabel(labels[side] + "边外扩")
                    Text("\(frame.sides[side]) pt").monospacedDigit().frame(minWidth: 38)
                    Stepper(labels[side] + "边外扩", value: amount, in: 0...48).labelsHidden()
                }.font(.caption)
            }
            VStack(alignment: .leading, spacing: 10) {
                ProfileBanner(id: nil)
                Text("云雀").font(.headline)
                    .foregroundStyle(Color.titleInk(fields?["text_color"] as? String ?? fields?["color"] as? String) ?? .primary)
                    .padding(.horizontal)
                Text("Lv.7").font(.caption).padding(.horizontal)
                Spacer(minLength: 16)
            }.frame(maxWidth: .infinity, minHeight: 225)
                .background(.white).clipShape(.rect(cornerRadius: 16))
                .overlay {
                    ThemeArtwork(path: path, cover: false, insets: cuts, sourceWidth: width, sourceHeight: height,
                                 bubbleScale: 0, regions: regions).opacity(opacity).padding(frame.overlay)
                }.padding(frame.clearance)
        }
    }

    private func change(_ index: Int, to value: Int) {
        var next = edges
        let span = index.isMultiple(of: 2) ? height : width
        let limit = max(0, span - next[(index + 2) % 4] - 1)
        next[index] = min(limit, max(0, value))
        guard next != edges, var fields = Entry.parse(style) else { return }
        for side in 0..<4 where regions.edges[side] != nil && !canLock(side, next) { return }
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
        let minSize = regions.minimum(edges, width: width, height: height, unit: unit)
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
                         bubbleScale: unit, regions: regions).opacity(opacity).scaleEffect(x: mine ? 1 : -1, y: 1)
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
                Text(profile ? "资料卡边框" : "九宫格气泡").font(.headline)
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
                    if !profile { glyph(reference, scale: max(0.001, scale)) }
                    ForEach(0..<4, id: \.self) { i in
                        if let pair = regions.edges[i] { handles(i, pair, scale: scale, cuts: edges) }
                    }
                    ForEach(4..<8, id: \.self) { pass in guide(pass, in: size, scale: max(0.001, scale), edges: edges) }
                }
                .frame(width: size.width, height: size.height)
                .position(x: proxy.size.width / 2, y: proxy.size.height / 2)
            }.frame(height: 204).padding(14)
            switches(regions)
            if profile {
                framePreview(fields, edges)
            } else {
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
}
