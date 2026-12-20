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

    var selectable: Bool {
        switch type {
        case .headsetMic, .bluetoothHFP, .usbAudio, .carAudio, .bluetoothLE: true
        default: false
        }
    }

    var label: String {
        if type == .builtInMic { return "内置麦克风" }
        return name.isEmpty ? "外接设备" : name
    }
}

nonisolated enum CallRoute: Equatable, Sendable {
    case automatic, speaker, receiver, device(String)

    // iOS also reports oldDeviceUnavailable when an unused accessory goes
    // away or a media connection switches to a two-way hands-free route.
    static func lostAccessory(previous: AVAudioSession.Port?, current: AVAudioSession.Port?,
                              input: AVAudioSession.Port?, selectingPhone: Bool) -> Bool {
        if previous == .builtInSpeaker || previous == .builtInReceiver { return false }
        if current == input, let input, [.bluetoothHFP, .bluetoothLE, .usbAudio, .carAudio].contains(input) { return false }
        if current == .headphones && input == .headsetMic { return false }
        if selectingPhone && (current == .builtInSpeaker || current == .builtInReceiver) { return false }
        return true
    }

    // Follow a connected headset by default. Clearing the last manual speaker
    // override matters even when the system already reports the desired input.
    func resolved(inputs: [CallDevice], current: CallDevice?, output: AVAudioSession.Port?,
                  defaultSpeaker: Bool) -> Self {
        guard self == .automatic else { return self }
        let choices = inputs.filter(\.selectable)
        if let current, choices.contains(where: { $0.id == current.id }) {
            return .device(current.id)
        }
        // Preserve wired playback even with a mic-less cable. A2DP, however,
        // needs to move to the headset's HFP port before starting capture.
        if output == .headphones && !choices.contains(where: { $0.type == .headsetMic }) { return .automatic }
        if output == .bluetoothA2DP, let hfp = choices.first(where: { $0.type == .bluetoothHFP }) {
            return .device(hfp.id)
        }
        if let first = choices.first { return .device(first.id) }
        if let output, output != .builtInSpeaker && output != .builtInReceiver { return .automatic }
        return defaultSpeaker ? .speaker : .receiver
    }

    func matches(input: CallDevice?, output: CallDevice?) -> Bool {
        guard let output else { return false }
        switch self {
        case .automatic: return true
        case .speaker: return output.type == .builtInSpeaker
        case .receiver: return output.type == .builtInReceiver
        case .device(let id):
            guard let input, input.id == id else { return false }
            switch input.type {
            case .bluetoothHFP: return output.type == .bluetoothHFP
            case .headsetMic: return output.type == .headphones
            default: return output.type == input.type
            }
        }
    }
}

nonisolated private struct RouteState: Equatable, Sendable {
    var input: CallDevice?
    var output: CallDevice?
    var devices = [CallDevice]()
    var rate: Double = 0
    var inputs = 0
    var outputs = 0

    var actual: CallOutput { CallOutput(port: output?.type, name: output?.name ?? "") }

    func sameStreams(as old: Self) -> Bool {
        input == old.input && output == old.output && rate == old.rate &&
            inputs == old.inputs && outputs == old.outputs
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
                          outputs: native.outputNumberOfChannels)
    }

    private func category(speaker: Bool) throws {
        let options: AVAudioSession.CategoryOptions = speaker
            ? [.mixWithOthers, .allowBluetoothHFP, .defaultToSpeaker]
            : [.mixWithOthers, .allowBluetoothHFP]
        if native.category != .playAndRecord || native.mode != .voiceChat ||
            native.categoryOptions.contains(.defaultToSpeaker) != speaker ||
            !native.categoryOptions.contains(.allowBluetoothHFP) {
            try native.setCategory(.playAndRecord, mode: .voiceChat, options: options)
        }
    }

    private func apply(_ target: CallRoute) throws {
        if target != .speaker { try native.overrideOutputAudioPort(.none) }
        switch target {
        case .device(let id):
            guard let port = native.availableInputs?.first(where: { $0.uid == id }) else {
                throw Failure.unavailable
            }
            try native.setPreferredInput(port)
        case .speaker:
            // A listener may have denied mic access. Never let an input
            // preference failure prevent switching to the loudspeaker.
            if native.preferredInput != nil { try? native.setPreferredInput(nil) }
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
        let needsActivation = !active || native.category != .playAndRecord || native.mode != .voiceChat
        if needsActivation {
            try category(speaker: request == .speaker || (request == .automatic && defaultSpeaker))
            try? native.setPreferredSampleRate(48_000)
            try? native.setPreferredIOBufferDuration(0.005)
            try? native.setPrefersNoInterruptionsFromSystemAlerts(true)
            // We handle oldDeviceUnavailable ourselves, including privacy
            // muting. Do not also interrupt a valid A2DP -> HFP handoff.
            try? native.setPrefersInterruptionOnRouteDisconnect(false)
        }
        if needsActivation || revalidate || selecting {
            try native.setActive(true)
            active = true
        }
        let before = snapshot()
        let target = request.resolved(inputs: before.devices, current: before.input,
                                      output: before.output?.type, defaultSpeaker: defaultSpeaker)
        let speaker = target == .speaker
        let changeDefault = native.categoryOptions.contains(.defaultToSpeaker) != speaker
        if changeDefault { try category(speaker: speaker) }
        if selecting || changeDefault || !target.matches(input: before.input, output: before.output) {
            try apply(target)
        }
        // The routing call can return before the I/O unit switches. Bound the
        // wait to the transition itself, never sleep in a realtime callback.
        var actual = snapshot()
        for delay in [60, 120, 240, 400] {
            if target.matches(input: actual.input, output: actual.output) { break }
            try await Task.sleep(for: .milliseconds(delay))
            actual = snapshot()
        }
        return (actual, target.matches(input: actual.input, output: actual.output))
    }

    func stop() {
        if active {
            try? native.setActive(false, options: .notifyOthersOnDeactivation)
            try? native.setPreferredInput(nil)
        }
        active = false
    }
}

/// AVAudioSession can block on route negotiation. Keep requests ordered off
/// the main actor and invalidate stale completions on leave or route loss.
@Observable final class AudioSession {
    private let device = AudioDriver()
    @ObservationIgnored private var queue: Task<Void, Never>?
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var opened = RouteState()
    @ObservationIgnored private var choice = CallRoute.automatic
    @ObservationIgnored var preferredSpeaker = true
    private var state = RouteState()
    private var pending: CallRoute?
    var selecting: Bool { pending != nil }
    var selectingPhone: Bool { pending == .speaker || pending == .receiver }
    var output: CallOutput { state.actual }
    var input: CallDevice? { state.input }
    var devices: [CallDevice] { state.devices }
    func using(_ device: CallDevice) -> Bool {
        CallRoute.device(device.id).matches(input: state.input, output: state.output)
    }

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
                completion(actual.output != nil && (!recording || (matched && actual.input != nil)))
            } catch {
                if request == generation { completion(false) }
            }
        }
    }

    func select(_ target: CallRoute, then completion: @escaping (Bool) -> Void) {
        let request = generation
        guard !selecting else { return }
        pending = target
        enqueue { [self] in
            guard request == generation else { return }
            let actual: RouteState
            let matched: Bool
            do {
                (actual, matched) = try await device.activate(recording: false, request: target,
                    defaultSpeaker: preferredSpeaker, revalidate: true, selecting: true)
            } catch {
                actual = await device.snapshot()
                matched = false
            }
            guard request == generation else { return }
            state = actual
            choice = matched ? target : .automatic
            pending = nil
            completion(matched)
        }
    }

    func refresh(then completion: @escaping (Bool) -> Void) {
        let request = generation
        enqueue { [self] in
            guard request == generation else { return }
            var actual = await device.snapshot()
            // Rebuilding RemoteIO or returning from Control Center can drop
            // a temporary speaker override. Repair that one transition only.
            if request == generation, !selecting, opened.actual == .speaker,
               actual.actual == .receiver, actual.devices.isEmpty,
               choice == .speaker || (choice == .automatic && preferredSpeaker) {
                _ = try? await device.activate(recording: false, request: .speaker,
                    defaultSpeaker: true, revalidate: true, selecting: true)
                actual = await device.snapshot()
            }
            guard request == generation else { return }
            let changed = !actual.sameStreams(as: opened)
            opened = actual
            state = actual
            completion(changed)
        }
    }

    func stop() {
        generation &+= 1
        pending = nil
        choice = .automatic
        state = RouteState()
        opened = RouteState()
        enqueue { [device] in await device.stop() }
    }
}
