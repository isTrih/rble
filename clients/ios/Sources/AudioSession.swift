import AVFAudio
import Foundation
import Observation
import UIKit

/// The permission sheet makes the scene inactive. Keep one user action
/// until the result *and* an active scene are both present. Real background,
/// route loss, a new channel or a dismissed check invalidates that action.
@Observable final class MicrophoneAccess {
    typealias Permission = AVAudioApplication.recordPermission
    @ObservationIgnored private let read: () -> Permission
    @ObservationIgnored private let prompt: () async -> Bool
    @ObservationIgnored private var completion: ((Bool) -> Void)?
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var active = true
    @ObservationIgnored private var result: Bool?
    private(set) var denied = false
    private(set) var pending = false

    init(read: @escaping () -> Permission = { AVAudioApplication.shared.recordPermission },
         prompt: @escaping () async -> Bool = { await AVAudioApplication.requestRecordPermission() }) {
        self.read = read
        self.prompt = prompt
        denied = read() == .denied
    }

    func cancel() {
        generation &+= 1
        completion = nil
        result = nil
        pending = false
    }

    func scene(active: Bool) {
        self.active = active
        if active {
            denied = read() == .denied
            deliver()
        }
    }

    func request(_ action: @escaping (Bool) -> Void) {
        guard active, !pending else { return }
        pending = true
        completion = action
        let state = read()
        if state != .undetermined {
            result = state == .granted
            deliver()
            return
        }
        let request = generation
        Task {
            let answer = await prompt()
            guard generation == request else { return }
            result = answer
            deliver()
        }
    }

    private func deliver() {
        guard active, let result, let action = completion else { return }
        denied = read() == .denied
        let allowed = result && read() == .granted
        cancel()
        action(allowed)
    }

    func settings() {
        if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
    }
}

/// Finish an in-flight reconnect on the way into background. This does not
/// keep idle sockets alive. Normal calls rely solely on actual audio I/O.
final class ReconnectWindow {
    private var id = UIBackgroundTaskIdentifier.invalid
    private var deadline: Task<Void, Never>?

    func begin() {
        guard id == .invalid else { return }
        id = UIApplication.shared.beginBackgroundTask(withName: "Rble voice handshake") { [weak self] in
            self?.end()
        }
        guard id != .invalid else { return }
        deadline = Task { [weak self] in
            try? await Task.sleep(for: .seconds(12))
            if !Task.isCancelled { self?.end() }
        }
    }

    func end() {
        deadline?.cancel()
        deadline = nil
        guard id != .invalid else { return }
        UIApplication.shared.endBackgroundTask(id)
        id = .invalid
    }
}

/// A requested route can differ from the one granted by iOS. Never present
/// a preference, a localized port name or the receive mute as the route.
nonisolated enum CallOutput: Equatable, Sendable {
    case idle, speaker, receiver, accessory(String)

    init(port: AVAudioSession.Port?, name: String) {
        switch port {
        case nil: self = .idle
        case .builtInSpeaker: self = .speaker
        case .builtInReceiver: self = .receiver
        default: self = .accessory(name.isEmpty ? "外接设备" : name)
        }
    }

    var name: String {
        switch self {
        case .idle: "未启用"
        case .speaker: "扬声器"
        case .receiver: "听筒"
        case .accessory(let name): name
        }
    }

    var icon: String {
        switch self {
        case .idle: "speaker"
        case .speaker: "speaker.wave.2.fill"
        case .receiver: "iphone"
        case .accessory: "headphones"
        }
    }
}

/// Only duplex ports are offered for explicit selection. HFP input selection
/// routes output as well. UIDs never leave this process or enter diagnostics.
nonisolated struct CallDevice: Equatable, Identifiable, Sendable {
    let id: String
    let name: String
    let type: AVAudioSession.Port

    init(id: String, name: String, type: AVAudioSession.Port) {
        self.id = id
        self.name = name
        self.type = type
    }

    init(_ port: AVAudioSessionPortDescription) {
        self.init(id: port.uid, name: port.portName, type: port.portType)
    }

    // The iOS SDK defines A2DP and Bluetooth LE as output-only ports.
    // Only Hands-Free Profile provides a selectable headset microphone.
    var handsFree: Bool { type == .bluetoothHFP }
    var wirelessOutput: Bool { handsFree || type == .bluetoothA2DP }
    var selectable: Bool {
        switch type {
        case .headsetMic, .bluetoothHFP, .usbAudio, .carAudio: true
        default: false
        }
    }

    var label: String {
        if type == .builtInMic { return "内置麦克风" }
        return name.isEmpty ? "外接设备" : name
    }
}

nonisolated enum CallRoute: Equatable, Sendable {
    case automatic, speaker, receiver, bluetooth, device(CallDevice)

    var handsFree: Bool {
        switch self {
        case .bluetooth: true
        case .device(let port): port.handsFree
        default: false
        }
    }

    var accessory: Bool {
        if case .device = self { return true }
        return self == .bluetooth
    }

    // iOS also reports oldDeviceUnavailable when an unused accessory goes
    // away or a media connection switches to a two-way hands-free route.
    static func lostAccessory(previous: AVAudioSession.Port?, current: AVAudioSession.Port?,
                              input: AVAudioSession.Port?, selectingPhone: Bool) -> Bool {
        if previous == .builtInSpeaker || previous == .builtInReceiver { return false }
        if previous == .bluetoothHFP && current == .bluetoothA2DP { return false }
        if current == input, let input, [.bluetoothHFP, .bluetoothLE, .usbAudio, .carAudio].contains(input) { return false }
        if current == .headphones && input == .headsetMic { return false }
        if selectingPhone && (current == .builtInSpeaker || current == .builtInReceiver) { return false }
        return true
    }

    // Follow a connected headset by default. Clearing the last manual speaker
    // override matters even when the system already reports the desired input.
    func resolved(inputs: [CallDevice], current: CallDevice?, output: AVAudioSession.Port?,
                  defaultSpeaker: Bool) -> Self {
        guard self == .automatic || self == .bluetooth else { return self }
        let choices = inputs.filter { self == .bluetooth ? $0.handsFree : $0.selectable }
        if let current, choices.contains(where: { $0.id == current.id }) {
            return .device(current)
        }
        if self == .bluetooth { return choices.first.map(Self.device) ?? .bluetooth }
        // Preserve wired playback even with a mic-less cable. A2DP, however,
        // needs to move to the headset's HFP port before starting capture.
        if output == .headphones && !choices.contains(where: { $0.type == .headsetMic }) { return .automatic }
        if output == .bluetoothA2DP || output == .bluetoothHFP {
            return choices.first(where: \.handsFree).map(Self.device) ?? .bluetooth
        }
        if let first = choices.first { return .device(first) }
        if let output, output != .builtInSpeaker && output != .builtInReceiver { return .automatic }
        return defaultSpeaker ? .speaker : .receiver
    }

    func matches(input: CallDevice?, output: CallDevice?) -> Bool {
        guard let output else { return false }
        switch self {
        case .automatic: return true
        case .speaker: return output.type == .builtInSpeaker
        case .receiver: return output.type == .builtInReceiver
        case .bluetooth: return input?.handsFree == true && output.handsFree
        case .device(let port):
            guard let input, input.selectable, input.id == port.id, input.type == port.type else { return false }
            switch input.type {
            case .bluetoothHFP: return output.type == .bluetoothHFP
            case .headsetMic: return output.type == .headphones
            default: return output.type == input.type
            }
        }
    }
}

/// RemoteIO does not provide VoiceProcessingIO. With a chat mode iOS disables
/// dynamic processing on this path and reduces playback level. Rble already
/// runs noise suppression and echo cancellation in the Rust audio engine.
nonisolated enum CallAudioProfile: Equatable, Sendable {
    case media, loudspeaker, duplex, handsFree

    static func resolve(recording: Bool, request: CallRoute, defaultSpeaker: Bool,
                        externalOutput: Bool) -> Self {
        switch request {
        case .automatic:
            if !recording && (defaultSpeaker || externalOutput) { return .media }
            return defaultSpeaker && !externalOutput ? .loudspeaker : .duplex
        case .speaker:
            // iOS only accepts a forced speaker override in playAndRecord.
            return recording || externalOutput ? .loudspeaker : .media
        case .bluetooth: return .handsFree
        case .device(let device): return device.handsFree ? .handsFree : .duplex
        case .receiver:
            return .duplex
        }
    }

    var category: AVAudioSession.Category { self == .media ? .playback : .playAndRecord }
    var options: AVAudioSession.CategoryOptions {
        if self == .media { return [.mixWithOthers] }
        if self == .handsFree { return [.mixWithOthers, .allowBluetoothHFP] }
        var options: AVAudioSession.CategoryOptions = [.mixWithOthers, .allowBluetoothHFP, .allowBluetoothA2DP]
        if self == .loudspeaker { options.insert(.defaultToSpeaker) }
        return options
    }
}

nonisolated struct RouteState: Equatable, Sendable {
    var input: CallDevice?
    var output: CallDevice?
    var devices = [CallDevice]()
    var rate: Double = 0
    var inputs = 0
    var outputs = 0
    var period: TimeInterval = 0
    var category: AVAudioSession.Category?
    var mode: AVAudioSession.Mode?

    var actual: CallOutput { CallOutput(port: output?.type, name: output?.name ?? "") }

    func sameStreams(as old: Self) -> Bool {
        category == old.category && mode == old.mode && input == old.input && output == old.output && rate == old.rate &&
            inputs == old.inputs && outputs == old.outputs && period == old.period
    }

    func ready(for target: CallRoute, recording: Bool) -> Bool {
        guard mode == .default, (8_000...192_000).contains(rate), outputs > 0,
              target.matches(input: input, output: output) else { return false }
        if target.handsFree && (category != .playAndRecord || period <= 0) { return false }
        if recording {
            guard category == .playAndRecord, inputs > 0, let input else { return false }
            if target == .speaker || target == .receiver { return input.type == .builtInMic }
        }
        return true
    }
}

// The two ports can appear in separate notifications. Once we pick a
// microphone, never switch to another headset with the same display name.
nonisolated struct HeadsetHandoff {
    private(set) var target: CallRoute
    private var last: RouteState?

    init(_ target: CallRoute) { self.target = target }

    mutating func discover(_ state: RouteState) -> Bool {
        target = target.resolved(inputs: state.devices, current: state.input,
            output: state.output?.type, defaultSpeaker: false)
        guard case .device(let port) = target else { return false }
        return state.devices.contains { $0.id == port.id && $0.handsFree }
    }

    mutating func stable(_ state: RouteState, recording: Bool) -> Bool {
        guard state.ready(for: target, recording: recording) else {
            last = nil
            return false
        }
        defer { last = state }
        return last.map { state.sameStreams(as: $0) } ?? false
    }
}

/// Only this actor mutates AVAudioSession. Negotiate the hardware route before
/// reopening RemoteIO at its real channel count and sample rate.
private actor AudioDriver {
    private enum Failure: Error { case unavailable }
    private let native = AVAudioSession.sharedInstance()
    private var active = false

    func snapshot() -> RouteState {
        guard active else { return RouteState() }
        let route = native.currentRoute
        return RouteState(input: route.inputs.first.map(CallDevice.init),
                          output: route.outputs.first.map(CallDevice.init),
                          devices: (native.availableInputs ?? []).map(CallDevice.init).filter(\.selectable),
                          rate: native.sampleRate, inputs: native.inputNumberOfChannels,
                          outputs: native.outputNumberOfChannels, period: native.ioBufferDuration,
                          category: native.category, mode: native.mode)
    }

    private func configure(_ profile: CallAudioProfile, revalidate: Bool) throws {
        let changed = !active || native.category != profile.category || native.mode != .default ||
            native.categoryOptions != profile.options
        if changed {
            try native.setCategory(profile.category, mode: .default, options: profile.options)
            // HFP owns its native rate and period. Do not ask the headset for
            // a phone speaker's clock during the profile handoff.
            if profile != .handsFree {
                try? native.setPreferredSampleRate(48_000)
                try? native.setPreferredIOBufferDuration(0.005)
            }
            try? native.setPrefersNoInterruptionsFromSystemAlerts(true)
            try? native.setPrefersInterruptionOnRouteDisconnect(false)
        }
        if changed || revalidate { try native.setActive(true) }
        active = true
    }

    private func apply(_ target: CallRoute) throws {
        if target != .speaker { try native.overrideOutputAudioPort(.none) }
        switch target {
        case .bluetooth: throw Failure.unavailable
        case .device(let device):
            guard let port = native.availableInputs?.first(where: { $0.uid == device.id && $0.portType == device.type }) else {
                throw Failure.unavailable
            }
            try native.setPreferredInput(port)
        case .speaker:
            // Pin the handset first, even if iOS still reports a headset as
            // preferred. Input selection can itself clear an output override.
            if let builtIn = native.availableInputs?.first(where: { $0.portType == .builtInMic }) {
                try? native.setPreferredInput(builtIn)
                if let source = builtIn.selectedDataSource { try? native.setInputDataSource(source) }
            }
            try native.overrideOutputAudioPort(.speaker)
        case .receiver:
            let builtIn = native.availableInputs?.first { $0.portType == .builtInMic }
            if native.preferredInput != nil || native.currentRoute.inputs.first?.portType != .builtInMic {
                try native.setPreferredInput(builtIn)
            }
        case .automatic:
            if native.preferredInput != nil { try native.setPreferredInput(nil) }
        }
    }

    func activate(recording: Bool, request: CallRoute, defaultSpeaker: Bool,
                  revalidate: Bool, selecting: Bool) async throws -> (RouteState, Bool) {
        if recording && AVAudioApplication.shared.recordPermission != .granted {
            throw CocoaError(.userCancelled)
        }
        let previous = snapshot()
        let external = previous.output.map { ![.builtInSpeaker, .builtInReceiver].contains($0.type) } ?? false
        // Opening the mic during A2DP playback is a profile switch, not a
        // request to record the phone while playing through a wireless headset.
        var target: CallRoute = request == .automatic && recording && previous.output?.wirelessOutput == true
            ? .bluetooth : request
        var profile = CallAudioProfile.resolve(recording: recording, request: target,
            defaultSpeaker: defaultSpeaker, externalOutput: external)
        if selecting && request == .automatic && previous.category == .playAndRecord {
            try apply(.automatic)
        }
        try configure(profile, revalidate: revalidate || selecting)
        let before = snapshot()
        if profile == .media {
            if request == .automatic, case .accessory = before.actual { target = .automatic }
            else { target = .speaker }
        } else {
            target = target.resolved(inputs: before.devices, current: before.input,
                output: before.output?.type, defaultSpeaker: defaultSpeaker)
            let desired: CallAudioProfile = target.handsFree ? .handsFree : target == .speaker ? .loudspeaker : .duplex
            if profile != desired {
                try configure(desired, revalidate: true)
                profile = desired
            }
        }
        if target.handsFree {
            return try await connectHeadset(target, recording: recording, selecting: selecting || revalidate)
        }
        if profile != .media && (selecting || previous.category != native.category || previous.mode != native.mode ||
            !before.ready(for: target, recording: recording) || profile == .loudspeaker && revalidate) {
            try apply(target)
        }
        var actual = snapshot()
        for delay in [60, 120, 240, 400] {
            if actual.ready(for: target, recording: recording) { return (actual, true) }
            try await Task.sleep(for: .milliseconds(delay))
            actual = snapshot()
            if delay == 120, target == .speaker, actual.actual != .speaker,
               request == .speaker || actual.actual == .receiver {
                try configure(.loudspeaker, revalidate: true)
                try apply(.speaker)
                actual = snapshot()
            }
        }
        return (actual, actual.ready(for: target, recording: recording))
    }

    // A2DP -> HFP can pass through the built-in receiver and expose a new
    // device before the clock or either bus is ready. Pin the requested UID
    // and wait for two matching observations, only while changing routes.
    private func connectHeadset(_ requested: CallRoute, recording: Bool,
                                selecting: Bool) async throws -> (RouteState, Bool) {
        var actual = snapshot()
        if !selecting && actual.ready(for: requested, recording: recording) {
            return (actual, true)
        }
        try native.overrideOutputAudioPort(.none)
        if native.preferredInput?.portType == .builtInMic { try native.setPreferredInput(nil) }
        var handoff = HeadsetHandoff(requested)
        var applied = false
        for attempt in 0...18 {
            if attempt > 0 { try await Task.sleep(for: .milliseconds(100)) }
            actual = snapshot()
            if handoff.discover(actual),
               !applied || (attempt == 8 && !actual.ready(for: handoff.target, recording: recording)) {
                // A port may disappear between availableInputs and setPreferredInput.
                do {
                    try apply(handoff.target)
                    applied = true
                    actual = snapshot()
                } catch {
                    applied = false
                }
            }
            if applied && handoff.stable(actual, recording: recording) { return (actual, true) }
        }
        return (actual, false)
    }

    func stop() {
        if active {
            try? native.setActive(false, options: .notifyOthersOnDeactivation)
            try? native.setPreferredInput(nil)
        }
        active = false
    }

    #if DEBUG && targetEnvironment(simulator)
    // Exercise the same speaker configuration used during capture, without
    // requesting permission, instantiating an input unit or reading PCM.
    func checkSpeakerProfile() throws -> Bool {
        defer { stop() }
        try configure(.loudspeaker, revalidate: true)
        try apply(.speaker)
        return native.category == .playAndRecord && native.mode == .default &&
            native.categoryOptions.contains(.defaultToSpeaker) && snapshot().actual == .speaker
    }
    #endif
}

/// AVAudioSession can block on route negotiation. Keep requests ordered off
/// the main actor and invalidate stale completions on leave or route loss.
@Observable final class AudioSession {
    private let device = AudioDriver()
    @ObservationIgnored private var queue: Task<Void, Never>?
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var opened = RouteState()
    @ObservationIgnored private var choice = CallRoute.automatic
    @ObservationIgnored private(set) var capturing = false
    @ObservationIgnored var preferredSpeaker = true
    private var state = RouteState()
    private var pending: CallRoute?
    var selecting: Bool { pending != nil }
    var automatic: Bool { choice == .automatic }
    var wireless: Bool { state.output?.wirelessOutput == true || choice.handsFree }
    var lostHeadset: Bool {
        if capturing && state.output?.wirelessOutput == true {
            if !CallRoute.bluetooth.matches(input: state.input, output: state.output) { return true }
        }
        return choice.accessory && !choice.matches(input: state.input, output: state.output)
    }
    var selectingPhone: Bool { pending == .speaker || pending == .receiver }
    var output: CallOutput { state.actual }
    var input: CallDevice? { state.input }
    var devices: [CallDevice] { state.devices }
    var audioPath: String {
        guard let category = state.category else { return "未启用" }
        if state.input?.handsFree == true && state.output?.handsFree == true { return "蓝牙通话 · HFP" }
        if state.output?.type == .bluetoothA2DP { return "蓝牙播放 · A2DP" }
        if state.mode != .default { return "系统通话模式" }
        if category == .playback { return "媒体播放" }
        if category == .playAndRecord { return "双向音频" }
        return "系统音频"
    }
    var sampleRate: Int { Int(state.rate) }
    func using(_ device: CallDevice) -> Bool {
        CallRoute.device(device).matches(input: state.input, output: state.output)
    }
    func didReopen() { opened = state }

    private func enqueue(_ action: @escaping @MainActor () async -> Void) {
        let before = queue
        queue = Task {
            await before?.value
            await action()
        }
    }

    func activate(recording: Bool, revalidate: Bool = false, then completion: @escaping (Bool) -> Void) {
        let request = generation
        enqueue { [self] in
            guard request == generation else { return }
            do {
                let (actual, matched) = try await device.activate(recording: recording, request: choice,
                    defaultSpeaker: preferredSpeaker, revalidate: revalidate, selecting: false)
                guard request == generation else { return }
                if opened.output == nil { opened = actual }
                state = actual
                // A denied duplex route must never silently open the phone mic.
                capturing = recording && matched && actual.input != nil
                completion(matched && (!recording || capturing))
            } catch {
                if request == generation { completion(false) }
            }
        }
    }

    func select(_ target: CallRoute, recording: Bool, then completion: @escaping (Bool) -> Void) {
        let request = generation
        guard !selecting else { return }
        pending = target
        enqueue { [self] in
            guard request == generation else { return }
            let actual: RouteState
            let matched: Bool
            do {
                (actual, matched) = try await device.activate(recording: recording, request: target,
                    defaultSpeaker: preferredSpeaker, revalidate: true, selecting: true)
            } catch {
                actual = await device.snapshot()
                matched = false
            }
            guard request == generation else { return }
            state = actual
            opened = actual
            capturing = recording && matched
            if matched, target == .bluetooth, let mic = actual.input {
                choice = .device(mic)
            } else {
                choice = matched ? target : .automatic
            }
            pending = nil
            completion(matched)
        }
    }

    func refreshChoices() {
        let request = generation
        enqueue { [self] in
            let devices = await device.snapshot().devices
            guard request == generation, !selecting, state.devices != devices else { return }
            state.devices = devices
        }
    }

    func refresh(then completion: @escaping (Bool) -> Void) {
        let request = generation
        enqueue { [self] in
            guard request == generation, !selecting else { return }
            var actual = await device.snapshot()
            // Rebuilding RemoteIO or returning from Control Center can drop
            // a temporary speaker override. Repair that one transition only.
            if request == generation, !selecting, opened.actual == .speaker,
               actual.actual == .receiver || (actual.actual == .speaker && actual.mode != .default),
               choice == .speaker || (choice == .automatic && preferredSpeaker && actual.devices.isEmpty) {
                _ = try? await device.activate(recording: capturing, request: .speaker,
                    defaultSpeaker: true, revalidate: true, selecting: true)
                actual = await device.snapshot()
            }
            guard request == generation, !selecting else { return }
            let changed = !actual.sameStreams(as: opened)
            opened = actual
            state = actual
            completion(changed)
        }
    }

    func stop() {
        generation &+= 1
        pending = nil
        capturing = false
        choice = .automatic
        state = RouteState()
        opened = RouteState()
        enqueue { [device] in await device.stop() }
    }

    #if DEBUG && targetEnvironment(simulator)
    static func checkSpeakerProfile() async throws -> Bool {
        try await AudioDriver().checkSpeakerProfile()
    }
    #endif
}
