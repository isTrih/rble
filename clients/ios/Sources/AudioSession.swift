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

/// AVAudioSession controls iOS routing. The Rust worker owns the RemoteIO
/// streams, signal processing, encoder and network queue.
private actor AudioDriver {
    private let native = AVAudioSession.sharedInstance()
    private var active = false

    // The same default device name can represent different sample rates
    // after headset insertion, Bluetooth profile changes or an interruption.
    nonisolated private struct Route: Equatable {
        let ports: [String]
        let rate: Double
        let inputs, outputs: Int
    }
    private var opened: Route?
    private var current: Route {
        let route = native.currentRoute
        return Route(ports: (route.inputs + route.outputs).map(\.uid),
                     rate: native.sampleRate, inputs: native.inputNumberOfChannels,
                     outputs: native.outputNumberOfChannels)
    }

    private var output: CallOutput {
        guard active else { return .idle }
        let port = native.currentRoute.outputs.first
        return CallOutput(port: port?.portType, name: port?.portName ?? "")
    }

    func snapshot() -> (CallOutput, Bool) {
        guard active else { return (.idle, false) }
        let next = current
        let changed = next != opened
        if changed { opened = next }
        return (output, changed)
    }

    private func voiceOptions(_ speaker: Bool) -> AVAudioSession.CategoryOptions {
        var options: AVAudioSession.CategoryOptions = [.mixWithOthers, .allowBluetoothHFP]
        if speaker { options.insert(.defaultToSpeaker) }
        return options
    }

    func activate(recording: Bool, speaker: Bool, revalidate: Bool) throws -> CallOutput {
        // Receiver routing needs playAndRecord even when just listening.
        // Only an explicit, permitted unmute opens a Rust input stream.
        if recording && AVAudioApplication.shared.recordPermission != .granted {
            throw CocoaError(.userCancelled)
        }
        let changed = !active || native.category != .playAndRecord || native.mode != .voiceChat
            || native.categoryOptions.contains(.defaultToSpeaker) != speaker
        if changed {
            try native.setCategory(.playAndRecord, mode: .voiceChat, options: voiceOptions(speaker))
            try? native.setPreferredSampleRate(48_000)
            try? native.setPreferredIOBufferDuration(0.005)
            try? native.setPrefersNoInterruptionsFromSystemAlerts(true)
        }
        if changed || revalidate {
            try native.setActive(true)
            let first = !active
            active = true
            // A temporary override also redirects the microphone. Never
            // steal an accessory on join, resume or mic changes.
            if speaker && output == .receiver { try? native.overrideOutputAudioPort(.speaker) }
            if first { opened = current }
        }
        return output
    }

    func select(speaker: Bool, automatic: Bool) throws -> CallOutput {
        guard active else { return .idle }
        try native.setCategory(.playAndRecord, mode: .voiceChat, options: voiceOptions(speaker))
        try native.overrideOutputAudioPort(speaker && !automatic ? .speaker : .none)
        return output
    }

    func stop() {
        if active { try? native.setActive(false, options: .notifyOthersOnDeactivation) }
        active = false
        opened = nil
    }
}

/// AVAudioSession can block on route negotiation. Keep the requests ordered
/// off the main actor and invalidate callbacks on leave or route loss.
@Observable final class AudioSession {
    private let device = AudioDriver()
    @ObservationIgnored private var queue: Task<Void, Never>?
    @ObservationIgnored private var generation = 0
    private(set) var output: CallOutput = .idle
    @ObservationIgnored var preferredSpeaker = true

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
                let result = try await device.activate(recording: recording, speaker: preferredSpeaker, revalidate: revalidate)
                guard request == generation else { return }
                output = result
                completion(true)
            } catch {
                if request == generation { completion(false) }
            }
        }
    }

    func select(speaker: Bool, automatic: Bool, then completion: @escaping (Bool) -> Void) {
        let request = generation
        enqueue { [self] in
            guard request == generation else { return }
            do {
                let result = try await device.select(speaker: speaker, automatic: automatic)
                guard request == generation else { return }
                preferredSpeaker = speaker
                output = result
                completion(true)
            } catch {
                if request == generation { completion(false) }
            }
        }
    }

    func refresh(then completion: @escaping (Bool) -> Void) {
        let request = generation
        enqueue { [self] in
            guard request == generation else { return }
            let (actual, changed) = await device.snapshot()
            guard request == generation else { return }
            output = actual
            completion(changed)
        }
    }

    func stop() {
        generation &+= 1
        output = .idle
        enqueue { [device] in await device.stop() }
    }
}
