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

/// AVAudioSession controls iOS routing. The Rust worker owns the RemoteIO
/// streams, signal processing, encoder and network queue.
private actor AudioDriver {
    private let native = AVAudioSession.sharedInstance()
    private var active = false
    private var duplex = false
    private(set) var speaker = true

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

    func changedRoute() -> Bool {
        guard active else { return false }
        let next = current
        guard next != opened else { return false }
        opened = next
        return true
    }

    private func voiceOptions(_ speaker: Bool) -> AVAudioSession.CategoryOptions {
        var options: AVAudioSession.CategoryOptions = [.mixWithOthers, .allowBluetoothHFP]
        if speaker { options.insert(.defaultToSpeaker) }
        return options
    }

    func activate(recording: Bool, revalidate: Bool = false) throws {
        // Retain the selected receiver/headset while muting. The Rust worker
        // closes its input endpoint independently of the output route.
        let needsDuplex = recording || (duplex && AVAudioApplication.shared.recordPermission == .granted)
        let category: AVAudioSession.Category = needsDuplex ? .playAndRecord : .playback
        let mode: AVAudioSession.Mode = needsDuplex ? .voiceChat : .default
        if !active || duplex != needsDuplex || native.category != category || native.mode != mode {
            try native.setCategory(category, mode: mode, options: needsDuplex ? voiceOptions(speaker) : [.mixWithOthers])
            // A headset or telephony route may negotiate a different rate.
            try? native.setPreferredSampleRate(48_000)
            try? native.setPreferredIOBufferDuration(0.005)
            try? native.setPrefersNoInterruptionsFromSystemAlerts(true)
        } else if !revalidate {
            return
        }
        try native.setActive(true)
        if !active { opened = current }
        active = true
        duplex = needsDuplex
    }

    func setSpeaker(_ on: Bool) throws {
        if active && duplex {
            try native.setCategory(.playAndRecord, mode: .voiceChat, options: voiceOptions(on))
            try native.overrideOutputAudioPort(.none)
        }
        speaker = on
    }

    var description: String {
        guard active else { return "系统默认" }
        return native.currentRoute.outputs.first?.portName ?? "系统默认"
    }

    func stop() {
        if active { try? native.setActive(false, options: .notifyOthersOnDeactivation) }
        active = false
        opened = nil
        duplex = false
    }
}

/// AVAudioSession can block on route negotiation. Keep the requests ordered
/// off the main actor and invalidate callbacks on leave or route loss.
final class AudioSession {
    private let device = AudioDriver()
    private var queue: Task<Void, Never>?
    private var generation = 0
    private(set) var description = "系统默认"
    private var refreshing = false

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
                try await device.activate(recording: recording, revalidate: revalidate)
                let route = await device.description
                guard request == generation else { return }
                description = route
                completion(true)
            } catch {
                if request == generation { completion(false) }
            }
        }
    }

    func setSpeaker(_ on: Bool, then completion: @escaping (Bool) -> Void) {
        enqueue { [self] in
            do { try await device.setSpeaker(on); completion(true) }
            catch { completion(false) }
        }
    }

    func refresh(then completion: @escaping (Bool) -> Void) {
        guard !refreshing else { return }
        refreshing = true
        let request = generation
        enqueue { [self] in
            defer { refreshing = false }
            let route = await device.description
            let changed = await device.changedRoute()
            guard request == generation else { return }
            description = route
            completion(changed)
        }
    }

    func stop() {
        generation &+= 1
        description = "系统默认"
        enqueue { [device] in await device.stop() }
    }
}
