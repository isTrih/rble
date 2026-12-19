import ActivityKit
import SwiftUI
import WidgetKit

private typealias State = VoiceAttributes.ContentState

private struct ChannelLabel: View {
    let state: State
    var body: some View {
        Text(state.name).font(.headline).lineLimit(1).privacySensitive()
    }
}

private struct DurationLabel: View {
    let state: State
    var body: some View {
        Text(state.entered, style: .timer)
            .monospacedDigit().lineLimit(1)
            .accessibilityLabel("通话时长")
    }
}

private struct CallStatus: View {
    let state: State
    let stale: Bool

    var body: some View {
        if stale {
            Label("打开 Rble 检查连接", systemImage: "arrow.up.right")
        } else {
            switch state.phase {
            case .connected: Label("\(state.members) 人", systemImage: "person.2.fill")
            case .interrupted: Label("音频暂停", systemImage: "pause.fill")
            case .reconnecting: Label("正在重连", systemImage: "arrow.triangle.2.circlepath")
            }
        }
    }
}

private struct Symbol: View {
    let state: State
    var lockScreen = false
    private var tint: Color {
        if !lockScreen { return state.phase == .connected ? .mint : .orange }
        return state.phase == .connected ? Color(red: 0.03, green: 0.44, blue: 0.33)
                                         : Color(red: 0.63, green: 0.27, blue: 0.02)
    }
    var body: some View {
        Image(systemName: state.phase == .connected ? "waveform" : "waveform.slash")
            .foregroundStyle(tint)
            .accessibilityHidden(true)
    }
}

@main struct VoiceActivity: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: VoiceAttributes.self) { context in
            let state = context.state
            HStack(spacing: 12) {
                Symbol(state: state, lockScreen: true)
                    .font(.title2.weight(.semibold))
                    .frame(width: 44, height: 44).background(.black.opacity(0.05), in: .circle)
                VStack(alignment: .leading, spacing: 5) {
                    ChannelLabel(state: state)
                    CallStatus(state: state, stale: context.isStale)
                        .font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
                }.frame(maxWidth: .infinity, alignment: .leading)
                VStack(alignment: .trailing, spacing: 5) {
                    DurationLabel(state: state).font(.headline).minimumScaleFactor(0.75)
                    Text("\(state.entered, style: .time) 加入").font(.caption).foregroundStyle(.secondary)
                }.frame(maxWidth: 94, alignment: .trailing).multilineTextAlignment(.trailing)
            }
            .padding(.leading, 25).padding(.trailing, 20).padding(.vertical, 18)
            .foregroundStyle(Color(red: 0.1, green: 0.13, blue: 0.23))
            .environment(\.colorScheme, .light)
            .activityBackgroundTint(Color(red: 0.96, green: 0.97, blue: 1))
            .activitySystemActionForegroundColor(.black)
        } dynamicIsland: { context in
            let state = context.state
            return DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    Symbol(state: state).font(.title3).padding(.leading, 12)
                }
                DynamicIslandExpandedRegion(.trailing) {
                    DurationLabel(state: state).font(.headline).fixedSize()
                }
                DynamicIslandExpandedRegion(.center) {
                    ChannelLabel(state: state)
                }
                DynamicIslandExpandedRegion(.bottom) {
                    HStack {
                        CallStatus(state: state, stale: context.isStale)
                        Spacer()
                        Text("\(state.entered, style: .time) 加入")
                    }.font(.subheadline).foregroundStyle(.secondary).padding(.horizontal, 8)
                }
            } compactLeading: {
                HStack(spacing: 3) {
                    Symbol(state: state)
                    if state.phase == .connected {
                        Text(state.members > 99 ? "99+" : "\(state.members)")
                            .font(.caption2.weight(.semibold)).monospacedDigit()
                            .accessibilityLabel("\(state.members) 人")
                    }
                }
            } compactTrailing: {
                DurationLabel(state: state).font(.caption).minimumScaleFactor(0.7).frame(maxWidth: 57)
            } minimal: {
                Symbol(state: state)
            }
            .keylineTint(.mint)
        }
    }
}
