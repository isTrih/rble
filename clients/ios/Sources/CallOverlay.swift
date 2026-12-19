import SwiftUI

struct PushToTalk: View {
    @Environment(Model.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduce
    @GestureState private var held = false
    @State private var cancelled = false
    var compact = false

    private var title: String {
        if cancelled { return "已取消" }
        if held && model.audio.muted { return "请先开麦" }
        return model.pressing ? "松开结束" : "按住说话"
    }

    var body: some View {
        Text(title)
            .foregroundStyle(model.audio.muted && !held ? Color.secondary : .white)
            .font(.subheadline.weight(.semibold)).lineLimit(1).minimumScaleFactor(0.8)
            .frame(maxWidth: .infinity, minHeight: 45)
            .background(held && model.audio.muted ? Color.orange : model.audio.muted ? .softIris :
                            model.pressing ? .leaf : .iris, in: .capsule)
            .scaleEffect(!reduce && held ? 0.94 : 1)
            .animation(reduce ? nil : .snappy(duration: 0.12), value: held)
            .contentShape(.capsule)
            .gesture(DragGesture(minimumDistance: 0).updating($held) { _, value, _ in value = true }
                .onChanged { gesture in
                    guard !cancelled else { return }
                    if abs(gesture.translation.height) > 46 || abs(gesture.translation.width) > (compact ? 62 : 100) {
                        cancelled = true
                        model.release()
                    } else if !model.pressing && !model.audio.muted { model.press() }
                }.onEnded { _ in model.release(); cancelled = false })
            .onChange(of: held) { _, down in
                if !down { model.release(); cancelled = false }
                else if model.audio.muted { model.error("麦克风已关闭，轻点麦克风可开启。") }
            }
            .sensoryFeedback(trigger: held) { _, down in
                if down && model.audio.muted { return .warning }
                return down ? .impact(weight: .medium) : .selection
            }
            .onDisappear { model.release() }
            .accessibilityAddTraits(.isButton)
            .accessibilityHint(model.audio.muted ? "先打开麦克风" : "双击并按住说话")
    }
}

/// The tile is independent of the navigation stack. Its handle drags while
/// the press-to-talk area retains exclusive ownership of touch-down and up.
struct CallOverlay: View {
    @Environment(Model.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduce
    @Environment(\.layoutDirection) private var direction
    @State private var trailing = true
    @State private var offset: CGFloat?
    @State private var compact = false
    @GestureState private var drag: CGSize = .zero

    var body: some View {
        if model.inCall {
            GeometryReader { geo in
                let ptt = model.connected && model.audio.pushToTalk && !compact
                let width = min(geo.size.width - 24, compact ? 58 : ptt ? 284 : 235)
                let half = width / 2 + 12
                let right = trailing == (direction == .leftToRight)
                let x = right ? geo.size.width - half : half
                let top: CGFloat = 85
                let bottom = max(top, geo.size.height - (model.path.isEmpty ? 59 : 119))
                let y = top + (bottom - top) * (offset ?? 1)
                HStack(spacing: 5) {
                    handle
                        .highPriorityGesture(DragGesture(minimumDistance: 6)
                            .updating($drag) { value, pos, _ in pos = value.translation }
                            .onEnded { value in
                                let dx = value.predictedEndTranslation.width
                                withAnimation(reduce ? nil : .snappy(duration: 0.24)) {
                                    trailing = (x + dx >= geo.size.width / 2) == (direction == .leftToRight)
                                    offset = min(1, max(0, (y + value.translation.height - top) / max(1, bottom - top)))
                                }
                            })
                        .onTapGesture {
                            if compact { compact = false } else { model.callSheet = true }
                        }
                        .accessibilityAddTraits(.isButton)
                        .accessibilityAction { if compact { compact = false } else { model.callSheet = true } }
                    if !compact {
                        if ptt { PushToTalk(compact: true).frame(width: 86) }
                        Button("收起", systemImage: "chevron.compact.right") { compact = true }
                            .frame(width: 35, height: 48).labelStyle(.iconOnly).contentShape(.rect)
                    }
                }
                .padding(.horizontal, compact ? 0 : 7)
                .frame(width: width, height: compact ? 58 : 66)
                .background(.regularMaterial, in: .rect(cornerRadius: compact ? 29 : 24))
                .shadow(color: .black.opacity(0.15), radius: 13, y: 4)
                .background {
                    if let visit = model.visit {
                        PictureAnchor(controller: model.picture, content: CallScene(model, visit: visit), automatic: model.pictureEnabled)
                            .allowsHitTesting(false)
                    }
                }
                .position(x: min(geo.size.width - half, max(half, x + drag.width)),
                          y: min(bottom, max(top, y + drag.height)))
                .onChange(of: model.connected, initial: true) { _, connected in
                    if connected && !model.path.isEmpty && !model.audio.pushToTalk { compact = true }
                }
                .onChange(of: model.path) { _, _ in
                    if !model.path.isEmpty && !model.audio.pushToTalk { compact = true }
                }
            }
        }
    }

    private var handle: some View {
        HStack(spacing: 7) {
            Image(systemName: model.connected ? "waveform" : "arrow.triangle.2.circlepath")
                .font(.title3.weight(.medium))
                .foregroundStyle(model.connected ? Color.leaf : .orange)
                .frame(width: 39, height: 39)
                .background(Color.leaf.opacity(0.12), in: .circle)
            if !compact {
                VStack(alignment: .leading, spacing: 4) {
                    Text(model.visit?.name ?? model.status).font(.subheadline.bold()).lineLimit(1)
                    if let visit = model.visit, model.connected {
                        Text("\(visit.count) 人 · \(visit.entered, style: .timer)")
                            .monospacedDigit().font(.caption).foregroundStyle(.secondary).lineLimit(1)
                    } else { Text(model.status).font(.caption).foregroundStyle(.secondary) }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
        }.frame(minWidth: 44, minHeight: 50).contentShape(.rect)
            .accessibilityElement(children: .combine)
            .accessibilityLabel(compact ? "展开语音小窗" : "通话控制，\(model.visit?.name ?? model.status)")
    }
}

struct CallSheet: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                if let room = model.room, let visit = model.visit {
                    HStack {
                        Label(room.udp ? "UDP" : "TCP", systemImage: "waveform")
                            .foregroundStyle(room.udp ? Color.leaf : .orange)
                        Spacer()
                        Text("\(visit.count) 人 · \(visit.entered, style: .time) 加入")
                        Text(visit.entered, style: .timer).monospacedDigit().frame(maxWidth: 82)
                    }.font(.subheadline).padding(.horizontal).padding(.vertical, 8)
                    MemberList(room: room)
                    VoiceBar()
                } else {
                    ProgressView(model.status).padding()
                    Button("离开语音", role: .destructive) { model.leave(); dismiss() }
                }
            }
            .navigationTitle(model.visit?.name ?? "语音").navigationBarTitleDisplayMode(.inline)
            .toolbar {
                if model.picture.supported && model.connected {
                    ToolbarItem(placement: .topBarLeading) {
                        Button("画中画", systemImage: "pip.enter") {
                            if model.picture.start() { dismiss() } else { model.error("当前设备暂时无法打开画中画。") }
                        }
                    }
                }
                ToolbarItem(placement: .topBarTrailing) { Button("收起") { dismiss() } }
            }
        }.presentationDetents([.medium, .large])
    }
}
