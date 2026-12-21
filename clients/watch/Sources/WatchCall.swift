import AVFAudio
import LiveCommunicationKit
import Foundation
import Observation

// The SDK's perform(_:) runs on a concurrent executor. Expose just this
// asynchronous entry point across isolation. Delegate setup, conversation
// inspection and event reporting stay on MainActor. Each action is donated
// to the system once and never touched by its sender again.
private struct SystemRequests: @unchecked Sendable {
    private let system: ConversationManager
    @MainActor var manager: ConversationManager { system }

    @MainActor init() {
        system = ConversationManager(configuration: .init(
            ringtoneName: nil, iconTemplateImageData: nil, maximumConversationGroups: 1,
            maximumConversationsPerConversationGroup: 1, includesConversationInRecents: false,
            supportsVideo: false, supportedHandleTypes: [.generic]))
    }

    func submit(_ action: sending ConversationAction) async throws {
        try await system.perform([action])
    }
}

/// One outgoing VoIP conversation, independent of navigation and the paired phone.
/// Only didActivate grants the audio/network lifecycle. No keep-alive audio.
@Observable @MainActor
final class WatchCall: NSObject, ConversationManagerDelegate {
    private(set) var room: Room?
    private(set) var started: Date?
    private(set) var people = 0
    private(set) var muted = true
    private(set) var deaf = false
    private(set) var blocked = false
    private(set) var transport = "正在连接"
    private(set) var recordingAllowed = false
    var error: WatchFailure?
    var showingControls = false
    var playback: (frames: Int, shortages: UInt64)? { native?.playback }

    @ObservationIgnored private let requests = SystemRequests()
    @ObservationIgnored private var callID: UUID?
    @ObservationIgnored private var active = false
    @ObservationIgnored private var accepted = false
    @ObservationIgnored private var ending = false
    @ObservationIgnored private var routeTask: Task<Void, Never>?
    @ObservationIgnored private var reconnect: Task<Void, Never>?
    @ObservationIgnored private var timeout: Task<Void, Never>?
    @ObservationIgnored private var ticket: String?
    @ObservationIgnored private var nextTicket: (() async throws -> String)?
    @ObservationIgnored private var host = ""
    @ObservationIgnored private var user = ""
    @ObservationIgnored private var native: NativeCall?
    @ObservationIgnored private var graph: WatchGraph?
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var attempts = 0

    override init() {
        super.init()
        requests.manager.delegate = self
        let notifications = NotificationCenter.default
        notifications.addObserver(self, selector: #selector(routeChanged), name: AVAudioSession.routeChangeNotification, object: nil)
        notifications.addObserver(self, selector: #selector(routeChanged), name: .AVAudioEngineConfigurationChange, object: nil)
        notifications.addObserver(self, selector: #selector(routeChanged), name: AVAudioSession.mediaServicesWereResetNotification, object: nil)
    }

    func start(room: Room, host: String, user: String, ticket: String, microphone: Bool,
               renew: @escaping @MainActor () async throws -> String) async throws {
        guard callID == nil else { throw WatchFailure.callBusy }
        let id = UUID()
        self.room = room
        self.host = host
        self.user = user
        self.ticket = ticket
        self.nextTicket = renew
        self.recordingAllowed = microphone
        error = nil
        callID = id
        transport = "正在加入频道"
        showingControls = true
        // The watch's compact system UI can show the raw handle, ignoring
        // displayName. The opaque channel instance belongs only in API calls.
        let handle = Self.channelHandle(room)
        let action = StartConversationAction(conversationUUID: id, handles: [handle], isVideo: false)
        timeout = Task {
            try? await Task.sleep(for: .seconds(22))
            if !Task.isCancelled, callID == id, started == nil {
                finish(active ? .voiceNetwork : .callTimeout)
            }
        }
        do {
            try await requests.submit(action)
        } catch {
            guard callID == id, !ending else { return }
            reset()
            throw Self.requestFailure(error as NSError)
        }
    }

    private static func channelHandle(_ room: Room) -> Handle {
        let title = room.title.split(whereSeparator: { $0.isWhitespace }).joined(separator: " ")
        let label = title.isEmpty || title == room.instance ? "Rble 语音" : "Rble · " + String(title.prefix(48))
        return Handle(type: .generic, value: label, displayName: label)
    }

    private func updateName() {
        guard let room else { return }
        let handle = Self.channelHandle(room)
        report(.conversationUpdated(.init(members: [handle], activeRemoteMembers: [handle])))
    }

    // LiveCommunicationKit may forward an underlying system transaction error.
    // Only display a category or numeric code, never the handle or userInfo.
    nonisolated static func requestFailure(_ error: NSError) -> WatchFailure {
        let cause = (error.userInfo[NSUnderlyingErrorKey] as? NSError) ?? error
        if cause.domain == "com.apple.CallKit.error.requesttransaction" {
            switch cause.code {
            case 1, 8: return .callDenied
            case 7: return .callBusy
            default: break
            }
        }
        return .systemCall(cause.code)
    }

    private func report(_ event: LiveCommunicationKit.Conversation.Event) {
        if let conversation = requests.manager.conversations.first(where: { $0.uuid == callID }) {
            requests.manager.reportConversationEvent(event, for: conversation)
        }
    }

    private func configure() {
        native?.configure(rate: active ? graph?.rate ?? 0 : 0, muted: muted || !recordingAllowed, deaf: deaf)
    }

    private func open(_ ticket: String) throws {
        guard let room, callID != nil, active else { return }
        generation += 1
        let attempt = generation
        let connection = try NativeCall(host: host, user: user, ticket: ticket, room: room.id) { [weak self] update in
            Task { @MainActor in
                guard let self, self.generation == attempt, self.callID != nil else { return }
                self.handle(update)
            }
        }
        native = connection
        try rebuild(connection)
        connection.begin()
    }

    private func rebuild(_ connection: NativeCall) throws {
        graph?.stop()
        graph = nil
        graph = try WatchGraph(connection, microphone: recordingAllowed)
        configure()
    }

    @objc nonisolated private func routeChanged() {
        Task { @MainActor [weak self] in self?.checkGraph() }
    }
    private func checkGraph() {
        guard active, native != nil else { return }
        routeTask?.cancel()
        routeTask = Task {
            do {
                try await Task.sleep(for: .milliseconds(180))
                guard active, let native else { return }
                if let graph, graph.engine.isRunning,
                   !recordingAllowed || graph.engine.inputNode.outputFormat(forBus: 0).sampleRate == Double(graph.rate) {
                    return
                }
                try rebuild(native)
            } catch is CancellationError { }
            catch { finish(.sound) }
        }
    }

    private func handle(_ update: VoiceUpdate) {
        guard let id = callID else { return }
        switch update.state {
        case 0: transport = "正在加入"
        case 1:
            people = update.people
            blocked = update.blocked
            transport = update.udp ? "UDP" : "TLS"
            attempts = 0
            if started == nil {
                started = .now
                timeout?.cancel()
                updateName()
                report(.conversationConnected(.now))
                // Keep the system's microphone switch in sync with our muted default.
                if muted { setMuted(true) }
            }
        case 2:
            dropLink()
            guard started != nil, attempts < 3 else { finish(.voiceNetwork); return }
            transport = "正在重连"
            reconnect = Task { [weak self] in await self?.recover(id) }
        case 4: finish(.sound)
        default: finish(.disconnected)
        }
    }

    private func recover(_ id: UUID) async {
        while attempts < 3 && callID == id && !Task.isCancelled {
            attempts += 1
            do {
                try await Task.sleep(for: .seconds(attempts))
                guard active, let nextTicket else { return }
                let grant = try await nextTicket()
                guard !Task.isCancelled, callID == id, active else { return }
                try open(grant)
                return
            } catch is CancellationError { return }
            catch WatchFailure.handoff { finish(nil); return }
            catch WatchFailure.expired { finish(.expired); return }
            catch WatchFailure.access { finish(.access); return }
            catch { dropLink() }
        }
        if callID == id && !Task.isCancelled { finish(.disconnected) }
    }

    func setMuted(_ value: Bool) {
        guard let id = callID, !ending else { return }
        if !value && (!recordingAllowed || blocked || deaf) { return }
        // Close the microphone gate immediately. Opening waits for the OS.
        if value { muted = true; configure() }
        Task {
            do { try await requests.submit(MuteConversationAction(conversationUUID: id, isMuted: value)) }
            catch { if callID == id, !ending, !value { self.error = .muteFailed } }
        }
    }
    func toggleOutput() { deaf.toggle(); configure() }

    func leave() {
        guard let id = callID, !ending else { return }
        ending = true
        dropLink()
        reconnect?.cancel()
        timeout?.cancel()
        timeout = Task {
            try? await Task.sleep(for: .seconds(4))
            if !Task.isCancelled, callID == id, ending { finish(nil) }
        }
        Task {
            do { try await requests.submit(EndConversationAction(conversationUUID: id)) }
            catch { if callID == id { finish(nil) } }
        }
    }

    private func dropLink() {
        generation += 1
        routeTask?.cancel()
        graph?.stop()
        graph = nil
        native?.stop()
        native = nil
    }

    private func reset() {
        showingControls = false
        dropLink()
        timeout?.cancel()
        reconnect?.cancel()
        nextTicket = nil
        ticket = nil
        user = ""
        host = ""
        callID = nil
        active = false
        accepted = false
        ending = false
        muted = true
        deaf = false
        recordingAllowed = false
        room = nil
        started = nil
        blocked = false
        attempts = 0
        people = 0
    }
    private func finish(_ reason: WatchFailure?) {
        report(.conversationEnded(.now, reason == nil ? .remoteEnded : .failed))
        reset()
        error = reason
    }

    // LiveCommunicationKit does not guarantee a main-thread callback. Hand
    // the action to one actor for validation and exactly one fulfill/fail.
    private struct Incoming: @unchecked Sendable { let action: ConversationAction }

    nonisolated func conversationManagerDidBegin(_ manager: ConversationManager) {}

    nonisolated func conversationManagerDidReset(_ manager: ConversationManager) {
        Task { @MainActor [weak self] in
            guard let self, callID != nil else { return }
            let interrupted = !ending
            reset()
            if interrupted { error = .callReset }
        }
    }

    nonisolated func conversationManager(_ manager: ConversationManager,
                                         conversationChanged conversation: LiveCommunicationKit.Conversation) {
        guard conversation.state == .left else { return }
        let id = conversation.uuid
        Task { @MainActor [weak self] in
            if let self, callID == id { reset() }
        }
    }

    nonisolated func conversationManager(_ manager: ConversationManager, perform action: ConversationAction) {
        let incoming = Incoming(action: action)
        Task { @MainActor [weak self] in
            guard let self else { incoming.action.fail(); return }
            perform(incoming.action)
        }
    }

    private func perform(_ action: ConversationAction) {
        guard action.conversationUUID == callID else { action.fail(); return }
        switch action {
        case let end as EndConversationAction:
            reset()
            end.fulfill(dateEnded: .now)
        case let start as StartConversationAction where !ending && !accepted:
            do {
                try AVAudioSession.sharedInstance().setCategory(.playAndRecord, mode: .voiceChat)
                accepted = true
                transport = "正在启用音频"
                start.fulfill(dateStarted: .now)
                updateName()
                report(.conversationStartedConnecting(.now))
                startAudioIfReady()
            } catch {
                start.fail()
                finish(.sound)
            }
        case let mute as MuteConversationAction where !ending:
            guard mute.isMuted || (started != nil && recordingAllowed && !blocked && !deaf) else {
                action.fail()
                return
            }
            if muted != mute.isMuted { muted = mute.isMuted; configure() }
            action.fulfill()
        default:
            action.fail()
        }
    }

    nonisolated func conversationManager(_ manager: ConversationManager, didActivate audioSession: AVAudioSession) {
        Task { @MainActor [weak self] in
            guard let self, callID != nil, !active, !ending else { return }
            active = true
            startAudioIfReady()
        }
    }

    // Activation and the outgoing action can arrive in either order.
    private func startAudioIfReady() {
        guard let id = callID, active, accepted, !ending else { return }
        do {
            if let native { try rebuild(native) }
            else if let ticket {
                self.ticket = nil
                transport = "正在连接"
                try open(ticket)
            } else {
                reconnect?.cancel()
                reconnect = Task { [weak self] in await self?.recover(id) }
            }
        } catch WatchFailure.disconnected { finish(.voiceNetwork) }
        catch { finish(.sound) }
    }

    nonisolated func conversationManager(_ manager: ConversationManager, didDeactivate audioSession: AVAudioSession) {
        Task { @MainActor [weak self] in
            guard let self else { return }
            active = false
            routeTask?.cancel()
            graph?.stop()
            graph = nil
        }
    }

    nonisolated func conversationManager(_ manager: ConversationManager, timedOutPerforming action: ConversationAction) {
        let id = action.conversationUUID
        let mute = action is MuteConversationAction
        Task { @MainActor [weak self] in
            guard let self, callID == id else { return }
            if mute { error = .muteFailed }
            else { finish(ending ? nil : .callTimeout) }
        }
    }
}
