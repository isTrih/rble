import ActivityKit
import Foundation

/// One continuous system activity per call. iOS renders time locally.
/// Roster refreshes, speaking transitions and audio callbacks never tick it.
final class LiveCall {
    private typealias Call = Activity<VoiceAttributes>
    private typealias State = VoiceAttributes.ContentState
    private var activityID: String?
    private var last: State?
    private var dismissed = false
    private var pending: Task<Void, Never>?

    init() {
        for id in Call.activities.map(\.id) {
            Task { await Self.finish(id) }
        }
    }

    // ActivityKit handles are not Sendable on every supported SDK.
    // Acquire each handle in the isolation domain that actually uses it.
    @concurrent private static func finish(_ id: String) async {
        guard let call = Call.activities.first(where: { $0.id == id }) else { return }
        await call.end(nil, dismissalPolicy: .immediate)
    }

    @concurrent private static func update(_ id: String, content: ActivityContent<State>, time: Date) async {
        guard !Task.isCancelled, let call = Call.activities.first(where: { $0.id == id }) else { return }
        await call.update(content, timestamp: time)
    }

    func close() {
        pending?.cancel()
        pending = nil
        last = nil
        dismissed = false
        if let id = activityID {
            activityID = nil
            Task { await Self.finish(id) }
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
        if let id = activityID {
            guard let activity = Call.activities.first(where: { $0.id == id }),
                  activity.activityState != .dismissed && activity.activityState != .ended else {
                close()
                dismissed = true
                return
            }
            guard state != last else { return }
            pending?.cancel()
            let time = Date.now
            pending = Task { await Self.update(id, content: content, time: time) }
        } else {
            guard !model.protected, ActivityAuthorizationInfo().areActivitiesEnabled else { return }
            activityID = try? Call.request(attributes: VoiceAttributes(), content: content, pushType: nil).id
        }
        last = state
    }
}
