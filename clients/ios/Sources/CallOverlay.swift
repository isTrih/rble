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

/// All coordinates are relative to the fixed overlay, never the moving handle.
struct CallTileBounds {
    let size: CGSize
    let width: CGFloat
    private var margin: CGFloat { min(size.width / 2, width / 2 + 12) }
    private var top: CGFloat { min(85, size.height / 2) }
    private var bottom: CGFloat { max(top, size.height - 59) }

    func center(right: Bool, fraction: CGFloat) -> CGPoint {
        CGPoint(x: right ? size.width - margin : margin, y: top + (bottom - top) * fraction)
    }

    func move(_ start: CGPoint, by delta: CGSize) -> CGPoint {
        CGPoint(x: min(size.width - margin, max(margin, start.x + delta.width)),
                y: min(bottom, max(top, start.y + delta.height)))
    }

    func fraction(_ y: CGFloat) -> CGFloat {
        min(1, max(0, (y - top) / max(1, bottom - top)))
    }
}

/// Keep the participant projection and AVKit bridge off the drag update path.
private struct CallPictureSource: View {
    @Environment(Model.self) private var model

    var body: some View {
        if let visit = model.visit {
            PictureAnchor(controller: model.picture, content: CallScene(model, visit: visit), automatic: model.pictureEnabled)
                .allowsHitTesting(false)
        }
    }
}

/// Only the handle drags. Press-to-talk owns its touch-down and release.
struct CallOverlay: View {
    static let dockHeight: CGFloat = 56
    @Environment(Model.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduce
    @Environment(\.layoutDirection) private var direction
    @State private var trailing = true
    @State private var fraction: CGFloat = 1
    @State private var compact = false
    @GestureState private var drag: CGPoint?
    private var docked: Bool { !model.path.isEmpty }
    private var collapsed: Bool { compact && !docked }

    var body: some View {
        if model.inCall {
            GeometryReader { geo in
                let ptt = model.connected && model.audio.pushToTalk && !collapsed
                let width = max(0, min(geo.size.width - 24, docked ? 570 : collapsed ? 58 : ptt ? 284 : 235))
                let bounds = CallTileBounds(size: geo.size, width: width)
                let right = trailing == (direction == .leftToRight)
                let start = bounds.center(right: right, fraction: fraction)
                let point = drag ?? start
                HStack(spacing: 5) {
                    handle
                        .highPriorityGesture(DragGesture(minimumDistance: 5, coordinateSpace: .global)
                            .updating($drag) { value, pos, transaction in
                                transaction.disablesAnimations = true
                                transaction.isContinuous = true
                                pos = bounds.move(start, by: value.translation)
                            }
                            .onEnded { value in
                                let endX = start.x + value.predictedEndTranslation.width
                                trailing = (endX >= geo.size.width / 2) == (direction == .leftToRight)
                                fraction = bounds.fraction(start.y + value.translation.height)
                            }, isEnabled: !docked)
                        .accessibilityIdentifier("call-handle")
                        .onTapGesture {
                            if collapsed { compact = false } else { model.callSheet = true }
                        }
                        .accessibilityAddTraits(.isButton)
                        .accessibilityAction { if collapsed { compact = false } else { model.callSheet = true } }
                    if !collapsed {
                        if ptt { PushToTalk(compact: true).frame(width: 86) }
                        if docked {
                            Button(model.audio.muted ? "打开麦克风" : "关闭麦克风",
                                   systemImage: model.audio.muted ? "mic.slash.fill" : "mic.fill") {
                                model.setMuted(!model.audio.muted)
                            }
                            .tint(model.audio.muted ? .secondary : Color.leaf)
                            .frame(width: 44, height: 44).labelStyle(.iconOnly).contentShape(.rect)
                            .disabled(!model.connected)
                        } else {
                            Button("收起", systemImage: "chevron.compact.right") { compact = true }
                                .frame(width: 35, height: 48).labelStyle(.iconOnly).contentShape(.rect)
                        }
                    }
                }
                .padding(.horizontal, collapsed ? 0 : 7)
                .frame(width: width, height: docked ? 52 : collapsed ? 58 : 66)
                // A live backdrop blur resamples the scrolling list at every
                // touch event. Translate a single opaque surface instead.
                .background {
                    RoundedRectangle(cornerRadius: docked ? 18 : collapsed ? 29 : 24)
                        .fill(Color(uiColor: .systemBackground))
                        .strokeBorder(Color.primary.opacity(0.07))
                        .shadow(color: .black.opacity(docked ? 0.07 : 0.13), radius: docked ? 4 : 7, y: 3)
                }
                .background { CallPictureSource() }
                .offset(x: docked ? 0 : point.x - geo.size.width / 2,
                        y: docked ? Self.dockHeight / 2 - geo.size.height / 2 : point.y - geo.size.height / 2)
                .animation(drag == nil && !docked && !reduce ? .snappy(duration: 0.2) : nil, value: drag == nil)
                .position(x: geo.size.width / 2, y: geo.size.height / 2)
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
            if !collapsed {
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
            .accessibilityLabel(collapsed ? "展开语音小窗" : "通话控制，\(model.visit?.name ?? model.status)")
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
