import AVFAudio
import CallKit
import Foundation
import Observation

/// One real CallKit call, independent of the navigation stack and paired phone.
/// Only didActivate grants the audio/network lifecycle. No keep-alive audio.
@Observable @MainActor
final class WatchCall: NSObject, @preconcurrency CXProviderDelegate {
    private(set) var room: Room?
    private(set) var started: Date?
    private(set) var people = 0
    private(set) var muted = true
    private(set) var deaf = false
    private(set) var blocked = false
    private(set) var transport = "正在连接"
    private(set) var recordingAllowed = false
    var error: WatchFailure?

    @ObservationIgnored private let provider: CXProvider
    @ObservationIgnored private let controller = CXCallController()
    @ObservationIgnored private var callID: UUID?
    @ObservationIgnored private var active = false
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
        let config = CXProviderConfiguration()
        config.maximumCallGroups = 1
        config.maximumCallsPerCallGroup = 1
        config.supportsVideo = false
        config.supportedHandleTypes = [.generic]
        config.includesCallsInRecents = false
        provider = CXProvider(configuration: config)
        super.init()
        provider.setDelegate(self, queue: .main)
        let notifications = NotificationCenter.default
        notifications.addObserver(self, selector: #selector(routeChanged), name: AVAudioSession.routeChangeNotification, object: nil)
        notifications.addObserver(self, selector: #selector(routeChanged), name: .AVAudioEngineConfigurationChange, object: nil)
        notifications.addObserver(self, selector: #selector(routeChanged), name: AVAudioSession.mediaServicesWereResetNotification, object: nil)
    }

    func start(room: Room, host: String, user: String, ticket: String, microphone: Bool,
               renew: @escaping @MainActor () async throws -> String) async throws {
        guard callID == nil else { throw WatchFailure.busy }
        let id = UUID()
        self.room = room
        self.host = host
        self.user = user
        self.ticket = ticket
        self.nextTicket = renew
        self.recordingAllowed = microphone
        if !microphone { muted = true }
        callID = id
        transport = "正在连接"
        let action = CXStartCallAction(call: id, handle: CXHandle(type: .generic, value: room.title))
        action.isVideo = false
        do {
            try await controller.request(CXTransaction(action: action))
        } catch {
            if callID == id { reset() }
            throw WatchFailure.systemCall
        }
        guard callID == id, started == nil else { return }
        timeout = Task {
            try? await Task.sleep(for: .seconds(22))
            if !Task.isCancelled, callID == id, started == nil { finish(.disconnected) }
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
                provider.reportOutgoingCall(with: id, connectedAt: started)
                // Keep the system's microphone switch in sync with our muted default.
                if muted { setMuted(true) }
            }
        case 2:
            dropLink()
            guard started != nil, attempts < 3 else { finish(.disconnected); return }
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
        guard let id = callID else { return }
        if !value && (!recordingAllowed || blocked || deaf) { return }
        // Close the microphone gate immediately. Opening always waits for CallKit.
        if value { muted = true; configure() }
        Task {
            do { try await controller.request(CXTransaction(action: CXSetMutedCallAction(call: id, muted: value))) }
            catch { if callID == id && !value { self.error = .systemCall } }
        }
    }
    func toggleOutput() { deaf.toggle(); configure() }

    func leave() {
        guard let id = callID else { return }
        dropLink()
        reconnect?.cancel()
        Task {
            do { try await controller.request(CXTransaction(action: CXEndCallAction(call: id))) }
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
        dropLink()
        timeout?.cancel()
        reconnect?.cancel()
        nextTicket = nil
        ticket = nil
        user = ""
        host = ""
        callID = nil
        active = false
        room = nil
        started = nil
        blocked = false
        attempts = 0
        people = 0
    }
    private func finish(_ reason: WatchFailure?) {
        if let id = callID { provider.reportCall(with: id, endedAt: .now, reason: reason == nil ? .remoteEnded : .failed) }
        reset()
        error = reason
    }

    func providerDidReset(_ provider: CXProvider) { reset() }

    func provider(_ provider: CXProvider, perform action: CXStartCallAction) {
        guard action.callUUID == callID else { action.fail(); return }
        do {
            let session = AVAudioSession.sharedInstance()
            try session.setCategory(.playAndRecord, mode: .voiceChat)
            provider.reportOutgoingCall(with: action.callUUID, startedConnectingAt: .now)
            action.fulfill()
        } catch {
            action.fail()
            finish(.sound)
        }
    }

    func provider(_ provider: CXProvider, didActivate audioSession: AVAudioSession) {
        guard let id = callID else { return }
        active = true
        do {
            if let native { try rebuild(native) }
            else if let ticket {
                self.ticket = nil
                try open(ticket)
            } else {
                reconnect?.cancel()
                reconnect = Task { [weak self] in await self?.recover(id) }
            }
        } catch { finish(.sound) }
    }

    func provider(_ provider: CXProvider, didDeactivate audioSession: AVAudioSession) {
        active = false
        routeTask?.cancel()
        graph?.stop()
        graph = nil
    }

    func provider(_ provider: CXProvider, perform action: CXSetMutedCallAction) {
        guard action.callUUID == callID, action.isMuted || (recordingAllowed && !blocked && !deaf) else {
            action.fail()
            return
        }
        muted = action.isMuted
        configure()
        action.fulfill()
    }
    func provider(_ provider: CXProvider, perform action: CXEndCallAction) {
        if action.callUUID == callID { reset() }
        action.fulfill()
    }
    func provider(_ provider: CXProvider, timedOutPerforming action: CXAction) {
        if (action as? CXCallAction)?.callUUID == callID { finish(.systemCall) }
    }
}
