import AVFAudio
import Network
import Foundation
import os

struct VoiceUpdate: Equatable, Sendable {
    let state: UInt32
    var people: Int = 0
    var blocked = false
    var udp = false
}

// Network.framework owns both paths. The Rust worker can only submit to this
// one immutable host. Never retain a callback buffer or log its contents.
private final class Relay: Sendable {
    private let queue = DispatchQueue(label: "com.chaozj.rble.watch.network", qos: .userInitiated)
    private let tls: NWConnection
    private let udp: NWConnection
    private struct Counters {
        var stopped = false
        var ready = false
        var datagrams = 0
        var frames = 0
    }
    private let counters = OSAllocatedUnfairLock(initialState: Counters())
    let changed: @Sendable (VoiceUpdate) -> Void

    init(host: String, changed: @escaping @Sendable (VoiceUpdate) -> Void) {
        self.changed = changed
        let tcp = NWProtocolTCP.Options()
        tcp.noDelay = true
        let control = NWParameters(tls: NWProtocolTLS.Options(), tcp: tcp)
        let voice = NWParameters.udp
        control.serviceClass = .interactiveVoice
        voice.serviceClass = .interactiveVoice
        let server = NWEndpoint.Host(host)
        tls = NWConnection(host: server, port: 64738, using: control)
        udp = NWConnection(host: server, port: 64738, using: voice)
    }

    func begin(_ call: NativeCall) {
        tls.stateUpdateHandler = { [weak self] state in
            if case .failed = state { self?.failed() }
        }
        udp.stateUpdateHandler = { [weak self] state in
            let ready = state == .ready
            self?.counters.withLock { $0.ready = ready }
        }
        tls.start(queue: queue)
        udp.start(queue: queue)
        receive(call, datagram: false)
        receive(call, datagram: true)
    }

    private func failed() {
        if !counters.withLock({ $0.stopped }) { changed(VoiceUpdate(state: 2)) }
    }

    private func receive(_ call: NativeCall, datagram: Bool) {
        let deliver: @Sendable (Data?, NWConnection.ContentContext?, Bool, NWError?) -> Void = {
            [weak self, weak call] data, _, completed, error in
            guard let self, let call, !counters.withLock({ $0.stopped }) else { return }
            if let data, !data.isEmpty {
                let accepted = data.withUnsafeBytes {
                    rble_watch_receive(call.handle, datagram, $0.bindMemory(to: UInt8.self).baseAddress, data.count)
                }
                if !accepted && !datagram { failed(); return }
            }
            if error != nil || (!datagram && completed) {
                if datagram { counters.withLock { $0.ready = false } }
                else { failed() }
                return
            }
            receive(call, datagram: datagram)
        }
        if datagram { udp.receiveMessage(completion: deliver) }
        else { tls.receive(minimumIncompleteLength: 1, maximumLength: 32_768, completion: deliver) }
    }

    func send(_ datagram: Bool, _ bytes: UnsafePointer<UInt8>, _ count: Int) -> Bool {
        let allowed = counters.withLock { state in
            guard !state.stopped else { return false }
            if datagram {
                guard state.ready, state.datagrams < 5 else { return false }
                state.datagrams += 1
            } else {
                guard state.frames < 16 else { return false }
                state.frames += 1
            }
            return true
        }
        guard allowed else { return false }
        (datagram ? udp : tls).send(content: Data(bytes: bytes, count: count), completion: .contentProcessed { [weak self] error in
            guard let self else { return }
            counters.withLock { state in
                if datagram { state.datagrams -= 1 } else { state.frames -= 1 }
            }
            if error != nil && !datagram { failed() }
        })
        return true
    }

    func stop() {
        counters.withLock { $0.stopped = true }
        tls.cancel()
        udp.cancel()
    }
}

// Immutable ownership. The last AVAudioEngine or network callback releases
// this object. The Rust worker joins before its unretained Relay is released.
final class NativeCall: Sendable {
    nonisolated(unsafe) let handle: OpaquePointer
    private let relay: Relay

    init(host: String, user: String, ticket: String, room: UInt32,
         changed: @escaping @Sendable (VoiceUpdate) -> Void) throws {
        let owner = Relay(host: host, changed: changed)
        let context = UInt(bitPattern: Unmanaged.passUnretained(owner).toOpaque())
        let native = Array(user.utf8).withUnsafeBufferPointer { name in
            Array(ticket.utf8).withUnsafeBufferPointer { grant in
                rble_watch_start(context, name.baseAddress, name.count, grant.baseAddress, grant.count, room,
                    { value, datagram, data, count in
                        guard let pointer = UnsafeRawPointer(bitPattern: value), let data else { return false }
                        return Unmanaged<Relay>.fromOpaque(pointer).takeUnretainedValue().send(datagram, data, count)
                    },
                    { value, state, people, blocked, udp in
                        guard let pointer = UnsafeRawPointer(bitPattern: value) else { return }
                        Unmanaged<Relay>.fromOpaque(pointer).takeUnretainedValue().changed(
                            VoiceUpdate(state: state, people: Int(people), blocked: blocked, udp: udp))
                    })
            }
        }
        guard let native else { throw WatchFailure.disconnected }
        handle = native
        relay = owner
    }

    // NWConnection queues the initial hello until start. Do not redeem a
    // takeover ticket if the local audio graph cannot actually run.
    func begin() { relay.begin(self) }

    func configure(rate: UInt32, muted: Bool, deaf: Bool) {
        // The source node produces 48 kHz mono even on a 24 kHz route.
        let duration = AVAudioSession.sharedInstance().ioBufferDuration
        let frames = duration.isFinite && duration > 0 ? Int((min(duration, 0.1) * 48_000).rounded()) : 480
        rble_watch_configure(handle, rate, muted, deaf, frames)
    }

    var playback: (frames: Int, shortages: UInt64) {
        (rble_watch_output_frames(handle), rble_watch_short_reads(handle))
    }

    func stop() {
        configure(rate: 0, muted: true, deaf: true)
        relay.stop()
    }

    deinit {
        relay.stop()
        rble_watch_close(handle)
    }
}

/// One engine for the active VoIP session. The output graph converts 48 kHz
/// mono to the hardware format. Rust resamples native input off the audio queue.
final class WatchGraph {
    let engine = AVAudioEngine()
    private(set) var rate: UInt32 = 0
    let call: NativeCall

    init(_ call: NativeCall, microphone: Bool) throws {
        self.call = call
        if microphone {
            // Not every watch route implements the voice-processing audio
            // unit. Keep the system voice-chat category on those routes.
            try? engine.inputNode.setVoiceProcessingEnabled(true)
            let input = engine.inputNode.outputFormat(forBus: 0)
            guard input.commonFormat == .pcmFormatFloat32, input.channelCount > 0,
                  (8_000...192_000).contains(input.sampleRate) else { throw WatchFailure.sound }
            let sink = AVAudioSinkNode { _, frames, data in
                let buffer = data.pointee.mBuffers
                let stride = Int(buffer.mNumberChannels)
                let n = Int(frames) * stride
                if stride > 0, n <= Int(buffer.mDataByteSize) / MemoryLayout<Float>.stride, let raw = buffer.mData {
                    rble_watch_capture(call.handle, raw.assumingMemoryBound(to: Float.self), n, stride)
                }
                return 0
            }
            engine.attach(sink)
            engine.connect(engine.inputNode, to: sink, format: input)
            rate = UInt32(input.sampleRate.rounded())
        } else {
            rate = 48_000
        }
        guard let pcm = AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 1),
              engine.outputNode.outputFormat(forBus: 0).channelCount > 0 else { throw WatchFailure.sound }
        let source = AVAudioSourceNode(format: pcm) { _, _, frames, data in
            let buffer = data.pointee.mBuffers
            if let raw = buffer.mData, Int(frames) <= Int(buffer.mDataByteSize) / MemoryLayout<Float>.stride {
                rble_watch_render(call.handle, raw.assumingMemoryBound(to: Float.self), Int(frames))
            }
            return 0
        }
        engine.attach(source)
        engine.connect(source, to: engine.mainMixerNode, format: pcm)
        engine.prepare()
        try engine.start()
    }

    func stop() {
        call.configure(rate: 0, muted: true, deaf: true)
        engine.stop()
    }
}
