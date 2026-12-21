import AVFoundation
import ImageIO
import UniformTypeIdentifiers

/// Re-encode a single picked clip using the Apple media pipeline. Audio
/// and video readers suspend on writer backpressure instead of queueing a
/// movie's worth of decoded samples. No container metadata is copied.
nonisolated enum ClipEncoder {
    struct Prepared: Sendable {
        let path: String
        var poster: String?
        var width = 0, height = 0, duration = 0
    }

    // Private intermediary. Only Rust performs lossy encoding before PUT.
    static func write(_ frame: CGImage, to url: URL) throws {
        guard let dest = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil) else {
            throw CocoaError(.fileWriteUnknown)
        }
        CGImageDestinationAddImage(dest, frame, nil)
        guard CGImageDestinationFinalize(dest) else { throw CocoaError(.fileWriteUnknown) }
    }

    @concurrent static func prepare(_ source: URL, in directory: URL) async throws -> Prepared {
        let asset = AVURLAsset(url: source)
        let seconds = try await asset.load(.duration).seconds
        let output = directory.appending(path: "clip.mp4")
        let poster = directory.appending(path: "cover.png")
        let hadAudio = try await !asset.loadTracks(withMediaType: .audio).isEmpty
        try await ClipEncoder.write(asset, to: output)
        try Task.checkCancellation()
        let clip = AVURLAsset(url: output)
        let duration = try await clip.load(.duration).seconds
        guard duration.isFinite, duration > 0, abs(duration - seconds) <= 1 else { throw CocoaError(.fileReadCorruptFile) }
        if hadAudio, try await clip.loadTracks(withMediaType: .audio).isEmpty { throw CocoaError(.fileReadCorruptFile) }
        guard let stream = try await clip.loadTracks(withMediaType: .video).first else { throw CocoaError(.fileReadCorruptFile) }
        let (dimensions, rotation) = try await stream.load(.naturalSize, .preferredTransform)
        let oriented = dimensions.applying(rotation)
        let w = abs(oriented.width.rounded()), h = abs(oriented.height.rounded())
        guard (1...8192).contains(w), (1...8192).contains(h) else { throw CocoaError(.fileReadCorruptFile) }
        let generator = AVAssetImageGenerator(asset: clip)
        generator.appliesPreferredTrackTransform = true
        generator.maximumSize = CGSize(width: 640, height: 640)
        let frame = try await generator.image(at: .zero)
        try write(frame.image, to: poster)
        return Prepared(path: output.path, poster: poster.path, width: Int(w), height: Int(h),
                        duration: max(1, Int((duration * 1000).rounded())))
    }

    // On iOS 18 AVFoundation drives each track on its own serial queue.
    // Only that queue touches the input/output and completion after setup.
    private final class QueuedTrack: @unchecked Sendable {
        private let output: AVAssetReaderTrackOutput
        private let input: AVAssetWriterInput
        private let queue = DispatchQueue(label: "rble.clip.encode", qos: .utility, autoreleaseFrequency: .workItem)
        private var completion: CheckedContinuation<Void, Error>?
        private var cancelled = false
        private var last: Int64?

        init(_ reader: AVAssetReader, _ writer: AVAssetWriter, _ output: AVAssetReaderTrackOutput,
             _ input: AVAssetWriterInput) throws {
            guard reader.canAdd(output), writer.canAdd(input) else { throw CocoaError(.fileReadCorruptFile) }
            output.alwaysCopiesSampleData = false
            reader.add(output)
            writer.add(input)
            self.output = output
            self.input = input
        }

        func copy() async throws {
            try await withTaskCancellationHandler {
                try await withCheckedThrowingContinuation { continuation in
                    queue.async { [self] in
                        completion = continuation
                        guard !cancelled else { return finish(CancellationError()) }
                        input.requestMediaDataWhenReady(on: queue) { [weak self] in self?.drain() }
                    }
                }
            } onCancel: {
                self.queue.async { [self] in
                    cancelled = true
                    finish(CancellationError())
                }
            }
        }

        private func drain() {
            guard completion != nil else { return }
            while input.isReadyForMoreMediaData {
                guard let sample = output.copyNextSampleBuffer() else { return finish() }
                if input.mediaType == .video && !keepFrame(sample.presentationTimeStamp, last: &last) { continue }
                guard input.append(sample) else { return finish(CocoaError(.fileWriteUnknown)) }
            }
        }

        private func finish(_ error: Error? = nil) {
            guard let completion else { return }
            self.completion = nil
            input.markAsFinished()
            if let error { completion.resume(throwing: error) }
            else { completion.resume() }
        }
    }

    private static func keepFrame(_ time: CMTime, last: inout Int64?) -> Bool {
        let tick = time.convertScale(30, method: .roundTowardZero).value
        if let last, tick <= last { return false }
        last = tick
        return true
    }

    @available(iOS 26, *)
    private struct Track {
        let provider: AVAssetReaderOutput.Provider<CMReadySampleBuffer<CMSampleBuffer.DynamicContent>>
        let receiver: AVAssetWriterInput.SampleBufferReceiver

        static func make(_ reader: AVAssetReader, _ writer: AVAssetWriter, _ output: AVAssetReaderTrackOutput,
                         _ input: AVAssetWriterInput) throws -> sending Track {
            guard reader.canAdd(output), writer.canAdd(input) else { throw CocoaError(.fileReadCorruptFile) }
            output.alwaysCopiesSampleData = false
            return Track(provider: reader.outputProvider(for: output), receiver: writer.inputReceiver(for: input))
        }

        func copy(video: Bool) async throws {
            defer { receiver.finish() }
            var last: Int64?
            while let sample = try await provider.next() {
                try Task.checkCancellation()
                if video && !keepFrame(sample.presentationTimeStamp, last: &last) { continue }
                try await receiver.append(sample)
            }
        }
    }

    @concurrent static func write(_ asset: AVURLAsset, to output: URL) async throws {
        guard let video = try await asset.loadTracks(withMediaType: .video).first else {
            throw CocoaError(.fileReadCorruptFile)
        }
        let sound = try await asset.loadTracks(withMediaType: .audio).first
        let duration = try await asset.load(.duration).seconds
        let (size, transform) = try await video.load(.naturalSize, .preferredTransform)
        guard duration.isFinite, duration > 0, duration <= 3600,
              (2...8192).contains(size.width), (2...8192).contains(size.height),
              size.width * size.height <= 40_000_000 else { throw CocoaError(.fileReadTooLarge) }
        let factor = min(1, 1280 / max(size.width, size.height), 720 / min(size.width, size.height))
        func even(_ side: CGFloat) -> Int { max(2, Int((side * factor / 2).rounded()) * 2) }
        let width = even(size.width), height = even(size.height)
        let budget = Int(240 * 1024 * 1024 * 8 / max(1, duration)) - 96_000
        let bitrate = min(1_900_000, budget, max(350_000, width * height * 2))
        let reader = try AVAssetReader(asset: asset)
        let writer = try AVAssetWriter(outputURL: output, fileType: .mp4)
        writer.shouldOptimizeForNetworkUse = true
        let raw = AVAssetReaderTrackOutput(track: video, outputSettings: [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        ])
        let compressed = AVAssetWriterInput(mediaType: .video, outputSettings: [
            AVVideoCodecKey: AVVideoCodecType.h264,
            AVVideoWidthKey: width, AVVideoHeightKey: height,
            AVVideoScalingModeKey: AVVideoScalingModeResizeAspect,
            AVVideoCompressionPropertiesKey: [
                AVVideoAverageBitRateKey: bitrate,
                AVVideoMaxKeyFrameIntervalDurationKey: 2,
                AVVideoAllowFrameReorderingKey: false
            ] as [String: Any]
        ])
        compressed.transform = CGAffineTransform(a: transform.a, b: transform.b, c: transform.c, d: transform.d,
                                                tx: transform.tx * factor, ty: transform.ty * factor)
        let soundIO: (AVAssetReaderTrackOutput, AVAssetWriterInput)?
        if let track = sound {
            let pcm = AVAssetReaderTrackOutput(track: track, outputSettings: [
                AVFormatIDKey: kAudioFormatLinearPCM, AVLinearPCMBitDepthKey: 16,
                AVLinearPCMIsFloatKey: false, AVLinearPCMIsNonInterleaved: false
            ] as [String: Any])
            let aac = AVAssetWriterInput(mediaType: .audio, outputSettings: [
                AVFormatIDKey: kAudioFormatMPEG4AAC, AVSampleRateKey: 48000,
                AVNumberOfChannelsKey: 2, AVEncoderBitRateKey: 96_000
            ] as [String: Any])
            soundIO = (pcm, aac)
        } else { soundIO = nil }
        try Task.checkCancellation()
        do {
            if #available(iOS 26, *) {
                let pictures = try Track.make(reader, writer, raw, compressed)
                let audio: Track?
                if let (pcm, aac) = soundIO { audio = try Track.make(reader, writer, pcm, aac) }
                else { audio = nil }
                try reader.start()
                try writer.start()
                writer.startSession(atSourceTime: .zero)
                async let frames: Void = pictures.copy(video: true)
                async let samples: Void? = audio?.copy(video: false)
                _ = try await (frames, samples)
            } else {
                let pictures = try QueuedTrack(reader, writer, raw, compressed)
                let audio = try soundIO.map { try QueuedTrack(reader, writer, $0.0, $0.1) }
                guard reader.startReading() else { throw reader.error ?? CocoaError(.fileReadCorruptFile) }
                guard writer.startWriting() else { throw writer.error ?? CocoaError(.fileWriteUnknown) }
                writer.startSession(atSourceTime: .zero)
                try await withThrowingTaskGroup(of: Void.self) { group in
                    group.addTask { try await pictures.copy() }
                    if let audio { group.addTask { try await audio.copy() } }
                    while try await group.next() != nil {}
                }
            }
            try Task.checkCancellation()
            guard reader.status == .completed else { throw reader.error ?? CocoaError(.fileReadCorruptFile) }
            await writer.finishWriting()
            guard writer.status == .completed else { throw writer.error ?? CocoaError(.fileWriteUnknown) }
        } catch {
            if reader.status == .reading { reader.cancelReading() }
            if writer.status == .writing { writer.cancelWriting() }
            throw error
        }
    }
}
