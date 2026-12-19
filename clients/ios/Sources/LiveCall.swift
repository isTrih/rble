import ActivityKit
import Foundation

/// One continuous system activity per call. iOS renders time locally.
/// Roster refreshes, speaking transitions and audio callbacks never tick it.
final class LiveCall {
    private typealias Call = Activity<VoiceAttributes>
    private typealias State = VoiceAttributes.ContentState
    private var activity: Call?
    private var last: State?
    private var dismissed = false
    private var pending: Task<Void, Never>?

    init() {
        for old in Call.activities {
            Task { await old.end(nil, dismissalPolicy: .immediate) }
        }
    }

    func close() {
        pending?.cancel()
        pending = nil
        last = nil
        dismissed = false
        if let old = activity {
            activity = nil
            Task { await old.end(nil, dismissalPolicy: .immediate) }
        }
    }

    func sync(_ model: Model) {
        guard model.liveEnabled, let visit = model.visit else { close(); return }
        guard !dismissed else { return }
        let phase: State.Phase = model.interrupted ? .interrupted : model.connected ? .connected : .reconnecting
        let state = State(name: String(visit.name.prefix(80)), members: visit.count,
                          entered: visit.entered, phase: phase)
        let content = ActivityContent(state: state,
                                      staleDate: phase == .reconnecting ? Date.now.addingTimeInterval(60) : nil)
        if let activity {
            if activity.activityState == .dismissed || activity.activityState == .ended {
                close()
                dismissed = true
                return
            }
            guard state != last else { return }
            pending?.cancel()
            let time = Date.now
            pending = Task {
                guard !Task.isCancelled else { return }
                await activity.update(content, timestamp: time)
            }
        } else {
            guard !model.protected, ActivityAuthorizationInfo().areActivitiesEnabled else { return }
            activity = try? Call.request(attributes: VoiceAttributes(), content: content, pushType: nil)
        }
        last = state
    }
}
