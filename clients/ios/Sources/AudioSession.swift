import AVFAudio
import Foundation

/// AVAudioSession controls iOS routing. The Rust worker owns the RemoteIO
/// streams, signal processing, encoder and network queue.
final class AudioSession {
    private let native = AVAudioSession.sharedInstance()
    private var active = false
    private var duplex = false
    private(set) var speaker = true

    // The same default device name can represent different sample rates
    // after headset insertion, Bluetooth profile changes or an interruption.
    private struct Route: Equatable {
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

    func activate(recording: Bool) throws {
        if active && (!recording || duplex) { return }
        if recording {
            try native.setCategory(.playAndRecord, mode: .voiceChat,
                                   options: speaker ? [.defaultToSpeaker, .allowBluetoothHFP] : [.allowBluetoothHFP])
        } else {
            try native.setCategory(.playback, mode: .default)
        }
        // A headset or telephony route may negotiate a different native rate.
        // CPAL uses that negotiated rate and Rust converts outside the callback.
        try? native.setPreferredSampleRate(48_000)
        try? native.setPreferredIOBufferDuration(0.005)
        try native.setActive(true)
        if !active { opened = current }
        active = true
        duplex = recording
    }

    func setSpeaker(_ on: Bool) throws {
        if active && duplex {
            try native.setCategory(.playAndRecord, mode: .voiceChat,
                                   options: on ? [.defaultToSpeaker, .allowBluetoothHFP] : [.allowBluetoothHFP])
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
