#if DEBUG && targetEnvironment(simulator)
import Foundation
import AVFAudio
import AVFoundation
import ActivityKit
import UIKit
import SwiftUI

/// Exercise the actual protocol using an isolated, loopback-only CA. This
/// code is excluded from both release and device builds. No mic is opened.
enum DebugChecks {
    private static var started = false
    static var adminVisible = false
    static var visibleTopic: Int64?
    static var latestVisible: Int64?
    static var located: Int64?
    static var remembered: Int64?
    static var rememberedOffset = 0
    static var restored: Int64?
    private struct Failure: Error { let step: String }
    private static func wait(_ step: String, until condition: () -> Bool) async throws {
        for _ in 0..<150 {
            if condition() { return }
            if Model.shared.failed { throw Failure(step: step) }
            try await Task.sleep(for: .milliseconds(100))
        }
        throw Failure(step: step)
    }

    // Simulate roster loss before a voice join. The network and both audio
    // devices stay closed. A stale end must not undo a headset disconnect.
    private static func interruptions(_ model: Model) throws {
        model.receive(Data(#"{"type":"voice","phase":"reconnecting","room":null}"#.utf8))
        model.audio.muted = false
        model.audio.deaf = false
        model.routeChanged(disconnected: true)
        guard model.audio.muted, model.audio.deaf else { throw Failure(step: "unplug") }
        model.audio.muted = false
        model.audio.deaf = false
        model.interruption(began: true)
        guard model.interrupted, model.audio.muted, model.outputMuted else { throw Failure(step: "pause") }
        model.routeChanged(disconnected: true)
        model.interruption(began: false, shouldResume: true)
        guard !model.interrupted, model.audio.deaf, model.audio.muted else { throw Failure(step: "headset") }
        model.audio.deaf = false
        model.interruption(began: true)
        model.interruption(began: false, shouldResume: false)
        model.interruption(began: false, shouldResume: true)
        guard !model.interrupted, model.outputMuted, model.audio.muted else { throw Failure(step: "end") }
        model.interruption(began: true)
        model.leave()
        guard !model.interrupted, model.phase == "offline" else { throw Failure(step: "canceljoin") }
    }

    private static func checkDecorations() throws {
        let pixels = CGSize(width: 100, height: 100)
        let slice = BubbleSlices(edges: [20, 20, 20, 20], source: pixels, pixels: pixels,
                                 unit: 0.5)
        let tight = TitleText(value: "队长", ink: .white, surface: .blue, limit: 88)
        let wide = TitleText(value: String(repeating: "队长", count: 12), ink: .white, surface: .blue, limit: 88)
        let guide = BubbleGuide(x: 50, y: 12, size: 32)
        let projected = guide.layout(width: 160, height: 96)
        guard projected.padding == [6, 39, 26, 25], projected.unit == 0.5,
              guide.moved(-500, 800, resize: false, width: 160, height: 96).fields == ["x": 0, "y": 64, "size": 32]
        else { throw Failure(step: "bubble text guide") }
        let mirrored = Decoration.margins([6, 39, 26, 25], mine: false)
        let minimum = Decoration.minimum([20, 20, 20, 20], unit: 0.5)
        guard mirrored.leading == 39, mirrored.trailing == 25, minimum == CGSize(width: 22, height: 22),
              slice.scale == 2, slice.caps.leading == 10, slice.caps.top == 10,
              Color.titleInk("#ABCDEF00") != nil, Color.titleInk("#ABCDEFXY") == nil,
              let a = ImageRenderer(content: tight).uiImage, a.size.width < 48,
              let b = ImageRenderer(content: wide).uiImage, b.size.width <= 88
        else { throw Failure(step: "compact titles and proportional nine-slice corners") }
    }

    private static func presentation() throws {
        try checkDecorations()
        try routes()
        let src = "https://player.bilibili.com/player.html?isOutside=true&bvid=BV1Y3mfzdEeC&autoplay=0&page=2"
        let video = VideoLink(src: src, label: "视频")
        let touch = src.replacingOccurrences(of: "player.bilibili.com/player.html",
                                             with: "www.bilibili.com/blackboard/webplayer/mbplayer.html")
        guard let original = video.playerURL, video.allows(original),
              let next = URL(string: touch + "&p=2"), video.allows(next),
              let wrong = URL(string: touch + "&p=3"), !video.allows(wrong),
              !video.allows(next.appending(queryItems: [.init(name: "autoplay", value: "1")])),
              VideoLink(src: src + "#more", label: "视频").playerURL == nil
        else { throw Failure(step: "guest player navigation") }
        let tile = CallTileBounds(size: CGSize(width: 390, height: 790), width: 235)
        let start = tile.center(right: true, fraction: 1)
        let moved = tile.move(start, by: CGSize(width: -72, height: -215))
        guard moved.x == start.x - 72, moved.y == start.y - 215,
              tile.center(right: false, fraction: tile.fraction(moved.y)).y == moved.y,
              tile.move(start, by: CGSize(width: -999, height: -999)) == tile.center(right: false, fraction: 0),
              tile.move(start, by: CGSize(width: 999, height: 999)) == start
        else { throw Failure(step: "call tile bounds") }
        let reset = try JSONDecoder().decode(NativeEvent.self, from: Data(#"{"type":"password_reset","message":"ok"}"#.utf8))
        guard case .passwordReset("ok") = reset else { throw Failure(step: "reset event") }
        guard let window = UIApplication.shared.connectedScenes.compactMap({ ($0 as? UIWindowScene)?.keyWindow }).first,
              window.traitCollection.userInterfaceStyle == .light else { throw Failure(step: "light interface") }
        let preview = SwitcherPreview()
        preview.hide(in: window, enabled: false)
        guard !preview.covered else { throw Failure(step: "automatic mask") }
        preview.hide(in: window, enabled: true)
        guard preview.covered else { throw Failure(step: "optional mask") }
        preview.restore()
        guard !preview.covered,
              CallOutput(port: .builtInReceiver, name: "speaker") == .receiver,
              CallOutput(port: .builtInSpeaker, name: "receiver") == .speaker,
              CallOutput(port: .bluetoothHFP, name: "Air") == .accessory("Air"),
              CallOutput(port: .headphones, name: "") == .accessory("外接设备"),
              CallOutput(port: nil, name: "speaker") == .idle else { throw Failure(step: "output types") }
    }

    private static func routes() throws {
        guard CallAudioProfile.resolve(recording: false, request: .automatic, defaultSpeaker: true, externalOutput: false) == .media,
              CallAudioProfile.resolve(recording: false, request: .speaker, defaultSpeaker: false, externalOutput: false) == .media,
              CallAudioProfile.resolve(recording: true, request: .speaker, defaultSpeaker: false, externalOutput: false) == .loudspeaker,
              CallAudioProfile.resolve(recording: false, request: .speaker, defaultSpeaker: true, externalOutput: true) == .loudspeaker,
              CallAudioProfile.resolve(recording: true, request: .automatic, defaultSpeaker: true, externalOutput: true) == .duplex,
              CallAudioProfile.resolve(recording: false, request: .receiver, defaultSpeaker: true, externalOutput: false) == .duplex,
              CallAudioProfile.duplex.options.contains([.allowBluetoothHFP, .allowBluetoothA2DP]),
              !CallAudioProfile.duplex.options.contains(.defaultToSpeaker)
        else { throw Failure(step: "session profiles") }
        let phone = CallDevice(id: "phone", name: "", type: .builtInMic)
        let headset = CallDevice(id: "headset", name: "Audio", type: .bluetoothHFP)
        let media = CallDevice(id: "media", name: "Audio", type: .bluetoothA2DP)
        let device = CallRoute.device(headset)
        let other = CallDevice(id: "another", name: "Audio", type: .bluetoothHFP)
        guard CallAudioProfile.resolve(recording: true, request: device, defaultSpeaker: true, externalOutput: false) == .handsFree,
              CallAudioProfile.handsFree.options.contains(.allowBluetoothHFP),
              !CallAudioProfile.handsFree.options.contains(.allowBluetoothA2DP),
              !media.selectable, !CallDevice(id: "LE", name: "LE", type: .bluetoothLE).selectable,
              CallRoute.bluetooth.resolved(inputs: [phone], current: phone, output: .builtInSpeaker, defaultSpeaker: true) == .bluetooth,
              CallRoute.bluetooth.resolved(inputs: [phone, headset], current: phone, output: .bluetoothA2DP, defaultSpeaker: true) == device,
              !device.matches(input: other, output: other),
              !CallRoute.bluetooth.matches(input: phone, output: media)
        else { throw Failure(step: "hands-free pairing") }
        var state = RouteState(input: headset, output: headset, rate: 16_000, inputs: 1, outputs: 1,
                               period: 0.01, category: .playAndRecord, mode: .default)
        let paired = state
        guard paired.ready(for: device, recording: true), paired.sameStreams(as: state)
        else { throw Failure(step: "hands-free buses") }
        state.rate = 8_000
        guard !paired.sameStreams(as: state) else { throw Failure(step: "hands-free clock") }
        state.inputs = 0
        guard !state.ready(for: device, recording: true), state.ready(for: device, recording: false)
        else { throw Failure(step: "hands-free microphone") }
        state.outputs = 0
        guard !state.ready(for: device, recording: false) else { throw Failure(step: "hands-free output") }
        var handoff = HeadsetHandoff(.bluetooth)
        var changing = RouteState(input: phone, output: media, rate: 48_000,
                                  inputs: 1, outputs: 2, period: 0.005, category: .playAndRecord, mode: .default)
        guard !handoff.discover(changing), !handoff.stable(changing, recording: true)
        else { throw Failure(step: "media is not duplex") }
        changing.devices = [phone, headset]
        guard handoff.discover(changing), handoff.target == device else { throw Failure(step: "delayed headset") }
        changing.devices = [phone, other]
        guard !handoff.discover(changing), handoff.target == device,
              !handoff.stable(paired, recording: true), !handoff.stable(changing, recording: true),
              !handoff.stable(paired, recording: true), handoff.stable(paired, recording: true)
        else { throw Failure(step: "interrupted headset pairing") }
        guard CallRoute.automatic.resolved(inputs: [phone], current: phone, output: .builtInReceiver, defaultSpeaker: true) == .speaker,
              CallRoute.automatic.resolved(inputs: [phone, headset], current: phone, output: .builtInSpeaker, defaultSpeaker: true) == device,
              CallRoute.speaker.resolved(inputs: [headset], current: headset, output: .bluetoothHFP, defaultSpeaker: false) == .speaker,
              CallRoute.automatic.resolved(inputs: [phone, media], current: phone, output: .builtInReceiver, defaultSpeaker: false) == .receiver,
              CallRoute.automatic.resolved(inputs: [phone, headset], current: phone, output: .bluetoothA2DP, defaultSpeaker: true) == device,
              CallRoute.automatic.resolved(inputs: [phone], current: phone, output: .headphones, defaultSpeaker: true) == .automatic,
              device.matches(input: headset, output: headset),
              !device.matches(input: phone, output: headset),
              !device.matches(input: headset, output: media),
              !CallRoute.speaker.matches(input: phone, output: .init(id: "out", name: "speaker", type: .builtInReceiver)),
              CallRoute.lostAccessory(previous: .bluetoothHFP, current: .builtInSpeaker, input: .builtInMic, selectingPhone: false),
              !CallRoute.lostAccessory(previous: .bluetoothHFP, current: .builtInSpeaker, input: .builtInMic, selectingPhone: true),
              !CallRoute.lostAccessory(previous: .bluetoothA2DP, current: .bluetoothHFP, input: .bluetoothHFP, selectingPhone: false),
              !CallRoute.lostAccessory(previous: .bluetoothHFP, current: .bluetoothA2DP, input: nil, selectingPhone: false),
              !CallRoute.lostAccessory(previous: .builtInSpeaker, current: .builtInSpeaker, input: .builtInMic, selectingPhone: false)
        else { throw Failure(step: "route decisions") }
    }

    private static func permissions() async throws {
        // Neither this fake nor the network checks access a real microphone.
        final class Prompt {
            var value: MicrophoneAccess.Permission = .undetermined
            var answer: CheckedContinuation<Bool, Never>?
            var results = [Bool]()
        }
        let fake = Prompt()
        let access = MicrophoneAccess(read: { fake.value }, prompt: {
            await withCheckedContinuation { fake.answer = $0 }
        })
        access.request { fake.results.append($0) }
        try await wait("permission prompt") { fake.answer != nil }
        access.scene(active: false)
        fake.value = .granted
        fake.answer?.resume(returning: true)
        fake.answer = nil
        try await Task.sleep(for: .milliseconds(30))
        guard access.pending, fake.results.isEmpty else { throw Failure(step: "inactive consent") }
        access.scene(active: true)
        access.scene(active: true)
        guard !access.pending, fake.results == [true] else { throw Failure(step: "deferred consent") }
        fake.value = .undetermined
        access.request { fake.results.append($0) }
        try await wait("background prompt") { fake.answer != nil }
        access.scene(active: false)
        access.cancel()
        fake.value = .granted
        fake.answer?.resume(returning: true)
        fake.answer = nil
        access.scene(active: true)
        try await Task.sleep(for: .milliseconds(30))
        guard fake.results == [true] else { throw Failure(step: "cancel consent") }
        fake.value = .denied
        access.request { fake.results.append($0) }
        guard access.denied, fake.results == [true, false] else { throw Failure(step: "revoked consent") }
        fake.value = .granted
        access.scene(active: true)
        guard !access.denied, fake.results == [true, false] else { throw Failure(step: "settings consent") }
    }

    private static func backgroundCall(_ model: Model, base: URL, expire: Bool) async throws {
        guard let session = model.room?.session, let visit = model.visit, visit.count > 0,
              model.audio.muted, !model.audio.deaf else { throw Failure(step: "invalid call") }
        let attempts = model.reconnects
        let destination = model.path
        let draft = model.draft.id
        let sessionAPI = AVAudioSession.sharedInstance()
        try await wait("output route") { model.route != .idle }
        let port = sessionAPI.currentRoute.outputs.first
        guard model.route == CallOutput(port: port?.portType, name: port?.portName ?? ""),
              sessionAPI.category == .playback, sessionAPI.mode == .default,
              model.route == .speaker, model.audioPath == "媒体播放", model.audioRate > 0
        else { throw Failure(step: "actual output") }
        for _ in 0..<5 {
            model.protect(true)
            model.protect(false)
            model.resume()
        }
        guard model.path == destination, model.draft.id == draft, !model.background,
              model.room?.session == session, model.visit?.entered == visit.entered else {
            throw Failure(step: "transient focus")
        }
        model.defaultSpeaker = false
        try await wait("listen only receiver request") { !model.switchingDevice }
        guard sessionAPI.category == .playAndRecord, sessionAPI.mode == .default,
              !sessionAPI.categoryOptions.contains(.defaultToSpeaker) else { throw Failure(step: "receiver preference") }
        // Simulator may expose a speaker with no receiver. In that case
        // require an explicit refusal and keep displaying the actual port.
        if sessionAPI.currentRoute.outputs.first?.portType != .builtInReceiver {
            guard model.failed, model.route != .receiver, model.message.hasPrefix("系统未切到") else {
                throw Failure(step: "unavailable receiver")
            }
            model.clearMessage()
        } else if model.route != .receiver || model.failed {
            throw Failure(step: "receiver routing")
        }
        model.defaultSpeaker = true
        try await wait("listen only speaker request") { !model.switchingDevice }
        guard sessionAPI.category == .playback, sessionAPI.mode == .default,
              !model.failed, model.route == .speaker, sessionAPI.currentRoute.outputs.first?.portType == .builtInSpeaker
        else { throw Failure(step: "speaker routing") }
        guard model.audio.muted && !model.audio.deaf else { throw Failure(step: "independent output") }
        // A missing UID must not open a different microphone or leak speech.
        // The next explicit speaker selection must undo only this safety pause.
        let missing = CallDevice(id: "rble-missing-hfp", name: "Unavailable", type: .bluetoothHFP)
        model.selectDevice(.device(missing))
        try await wait("unavailable headset") { !model.switchingDevice }
        guard model.failed, model.audio.muted, model.audio.deaf, model.pausedAfterUnplug, model.route == .idle
        else { throw Failure(step: "headset rejection") }
        model.selectOutput(true)
        try await wait("headset failure recovery") { !model.switchingDevice }
        guard !model.failed, !model.pausedAfterUnplug, !model.audio.deaf, model.audio.muted, model.route == .speaker
        else { throw Failure(step: "headset rejection recovery") }
        // Simulate a real disconnect after the call is active. Selecting a
        // device must reactivate listening but must never reopen a closed mic.
        model.routeChanged(disconnected: true)
        guard model.pausedAfterUnplug, model.audio.muted, model.audio.deaf, model.route == .idle
        else { throw Failure(step: "disconnected gate") }
        model.selectOutput(true)
        try await wait("reactivate speaker") { !model.switchingDevice }
        guard !model.pausedAfterUnplug, model.audio.muted, !model.audio.deaf, model.route == .speaker
        else { throw Failure(step: "listen after unplug") }
        model.toggleOutput()
        model.selectOutput(true)
        try await wait("silent route") { !model.switchingDevice }
        guard model.audio.deaf, model.audio.muted else { throw Failure(step: "silent preference") }
        model.toggleOutput()
        try await Task.sleep(for: .milliseconds(500))
        guard sessionAPI.category == .playback, sessionAPI.mode == .default, model.route == .speaker,
              sessionAPI.currentRoute.outputs.first?.portType == .builtInSpeaker
        else { throw Failure(step: "speaker after RemoteIO restart") }
        model.send("diagnostics")
        try await wait("playback") { (model.quality?.playback.outputCallbacks ?? 0) > 0 }
        model.checkAudio()
        try await wait("device callback verification") { model.callbackStatus == "播放正常" }
        guard !model.audioNeedsRetry, model.quality?.playback.inputSignal == 0
        else { throw Failure(step: "listen-only callbacks") }
        let initial = model.quality?.playback.outputCallbacks ?? 0
        let capability = !model.picture.supported ? "unsupported" : model.picture.possible ? "ready" : "unavailable"
        try capability.write(to: base.appending(path: "picture"), atomically: true, encoding: .utf8)
        try "ready".write(to: base.appending(path: "switch"), atomically: true, encoding: .utf8)
        try await wait("background") { model.background }
        let start = Date.now
        while model.protected && Date.now.timeIntervalSince(start) < 70 {
            try await Task.sleep(for: .milliseconds(250))
        }
        guard !model.background, !model.protected, Date.now.timeIntervalSince(start) > 30 else {
            throw Failure(step: "foreground")
        }
        try await Task.sleep(for: .seconds(2))
        if expire {
            try await wait("rejoin") { model.reconnects > attempts && model.room?.current == visit.channel && model.room?.udp == true }
        } else if model.room?.session != session || model.reconnects != attempts {
            throw Failure(step: "unnecessary reconnect")
        }
        guard model.visit?.entered == visit.entered, model.audio.pushToTalk,
              model.phase == "connected", model.audio.muted, !model.audio.deaf, !model.interrupted else {
            throw Failure(step: "call continuity")
        }
        model.send("diagnostics")
        try await wait("resumed playback") { (model.quality?.playback.outputCallbacks ?? 0) > (expire ? 0 : initial) }
        let resumed = model.quality?.playback.outputCallbacks ?? 0
        try await Task.sleep(for: .milliseconds(350))
        model.send("diagnostics")
        try await wait("live playback") { (model.quality?.playback.outputCallbacks ?? 0) > resumed }
        guard model.quality?.playback.inputCallbacks == 0 else { throw Failure(step: "mic privacy") }
        guard sessionAPI.category == .playback, sessionAPI.mode == .default,
              sessionAPI.currentRoute.outputs.first?.portType == .builtInSpeaker
        else { throw Failure(step: "speaker after foreground") }
        model.toggleOutput()
    }

    private static func ornaments(_ model: Model, base: URL) async throws {
        try await wait("artwork enabled") { model.files.enabled }
        var importResult: ImportedCosmetic?
        model.files.importArt(base.appending(path: "photo.png")) { importResult = $0 }
        try await wait("cosmetic import") { !model.files.busy }
        guard let chosen = importResult, chosen.asset.width == 800, chosen.asset.height == 450,
              chosen.asset.staticKey.hasPrefix("media/"), chosen.asset.staticFormat == "webp",
              let file = chosen.preview, UIImage(contentsOfFile: file)?.cgImage?.width == 160,
              model.draft.attachments.isEmpty else { throw Failure(step: "admin upload") }
        guard let worn = model.account?.equipment, worn.nameplate == "领航员",
              worn.badges.first?.text == "星火" else { throw Failure(step: "worn names") }
        let refs = [worn.avatar, worn.avatarFrame, worn.title, worn.badge, worn.chatBubble,
                    worn.profileBackground, worn.uiBackground].compactMap { $0?.first?.art }
        guard refs.count == 7 else { throw Failure(step: "equipment keys") }
        for var key in refs {
            guard let still = await model.files.decoration(key), still.base.motion == nil,
                  UIImage(contentsOfFile: still.base.path)?.cgImage?.width == 96 else {
                throw Failure(step: "still image")
            }
            if still.kind == "chat_bubble" {
                guard still.insets == [9, 9, 9, 9], still.padding == [8, 20, 8, 12],
                      still.corner != nil else { throw Failure(step: "nine slice") }
            }
            if still.kind == "avatar_frame", still.layers.count != 1 { throw Failure(step: "frame layer") }
            if still.kind == "title", still.textColor != 0xF9FFFF { throw Failure(step: "original title color") }
            if still.kind == "badge" || still.kind == "avatar" { continue }
            key.motion = true
            guard still.canAnimate, let moving = await model.files.decoration(key),
                  moving.base.path == still.base.path, let tile = moving.base.motion, tile.delays.count == 2,
                  UIImage(contentsOfFile: tile.path)?.cgImage?.width == tile.width * tile.columns else {
                throw Failure(step: "animated artwork")
            }
        }
    }

    private static func media(_ model: Model, base: URL) async throws {
        let files = model.files
        try await wait("media permissions") { files.canAvatar && files.allowFile }
        let voice = model.room?.session
        let image = base.appending(path: "photo.png")
        files.pick(avatar: true) { try PickedMedia(image, movie: false) }
        try await wait("avatar") { !files.busy && model.account?.avatarAssetId != nil }
        guard let face = model.account?.avatarAssetId,
              let path = await files.preview(PictureKey(kind: "avatar", id: face)),
              FileManager.default.fileExists(atPath: path) else { throw Failure(step: "avatar preview") }
        files.pick(avatar: false) { try PickedMedia(image, movie: false) }
        try await wait("picture") { !files.busy && model.draft.attachments.count == 1 }
        files.pick(avatar: false) { try PickedMedia(base.appending(path: "sample.mp4"), movie: true) }
        try await wait("video") { !files.busy && model.draft.attachments.count == 2 }
        let parts = model.draft.attachments
        for file in parts {
            guard let target = file.target, let path = await files.preview(target),
                  FileManager.default.fileExists(atPath: path) else { throw Failure(step: "preview") }
        }
        model.submit()
        try await wait("media message") { model.draft.pending == nil && model.timeline?.messages.last?.content?.attachments == parts }
        guard let post = model.timeline?.messages.last, let id = parts.last?.uploadId else { throw Failure(step: "post") }
        files.open(id)
        try await wait("video in app") { files.opened?.video == true && files.opened?.url.isFileURL == true }
        guard let movie = files.opened?.url else { throw Failure(step: "missing local clip") }
        let asset = AVURLAsset(url: movie)
        guard let video = try await asset.loadTracks(withMediaType: .video).first,
              try await !asset.loadTracks(withMediaType: .audio).isEmpty else { throw Failure(step: "video audio track") }
        let size = try await video.load(.naturalSize)
        let original = try base.appending(path: "sample.mp4").resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0
        let encoded = try movie.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0
        guard max(size.width, size.height) <= 1280, encoded > 0, encoded < original else {
            throw Failure(step: "local compression")
        }
        try "\(original) \(encoded)".write(to: base.appending(path: "movie-bytes"), atomically: true, encoding: .utf8)
        files.close()
        files.open(id)
        try await wait("reopen cached movie") { files.opened?.video == true }
        files.mediaCache()
        try await wait("media usage") { !files.checkingCache && (files.cacheBytes ?? 0) >= encoded }
        files.mediaCache(clear: true)
        try await wait("clear media") { !files.checkingCache && files.cacheBytes == 0 }
        guard let playing = files.opened?.url, FileManager.default.fileExists(atPath: playing.path) else {
            throw Failure(step: "active movie after cleanup")
        }
        files.close()
        guard let imageID = parts.first?.uploadId else { throw Failure(step: "image id") }
        files.open(imageID)
        try await wait("image in app") { files.opened?.video == false && files.opened?.url.isFileURL == true }
        guard let other = model.places?.first(where: { $0.id == 101 }) else { throw Failure(step: "forward target") }
        files.forward(to: other)
        try await wait("forward completed") { files.opening == nil && files.forwarding == nil }
        model.draft = Draft(text: "更新说明", editing: post.id)
        model.submit()
        try await wait("retain media") {
            model.draft.pending == nil && model.timeline?.messages.last?.content?.text == "更新说明"
                && model.timeline?.messages.last?.content?.attachments == parts
        }
        _ = model.messageAction(["kind": "withdraw", "id": post.id])
        try await wait("withdraw attachment") { model.timeline?.messages.last?.content == nil }
        guard voice == model.room?.session, model.room?.udp == true else { throw Failure(step: "voice during upload") }
        guard let home = model.selected else { throw Failure(step: "source channel") }
        model.browse(other)
        try await wait("reference forwarding") { model.timeline?.messages.last?.content?.attachments?.first == parts.first }
        model.browse(home)
        try await wait("return to channel") { model.timeline?.channel.instance == home.instance }
        files.clearAvatar()
        try await wait("clear avatar") { !files.busy && model.account?.avatarAssetId == nil }
    }

    // Only the disposable media lab sets both flags. No persistent sandbox
    // or real server may be used for these mutation tests.
    private static func administration(_ model: Model, base: URL, screenshot: Bool) async throws {
        func request(_ action: Fields) async throws -> Entry {
            var result: Fields?
            var finished = false
            model.admin.request(action) { value in result = value; finished = true }
            try await wait("management response") { finished }
            guard let result else { throw Failure(step: "management operation") }
            return Entry(raw: result)
        }
        for name in ["users","roles","invites","audit","overrides","media","cosmetics"] {
            let page = AdminPage(name)
            page.load(model)
            try await wait("management list") { !page.busy }
            guard !page.failed else { throw Failure(step: "management list") }
        }
        let state = try await request(["kind": "status"])
        guard state.flag("voice_online"), state.number("voice_members") > 0,
              state.flag("media_configured"), state.number("schema") >= 10 else { throw Failure(step: "server status") }
        if state.number("schema") >= 18 {
            let session = model.room?.session
            let action: Fields = ["kind": "list", "resource": "roles"]
            let roles = try await request(action).items("roles")
            guard let actor = model.account, let member = roles.first(where: { $0.id == 1 }),
                  let owner = roles.first(where: { $0.id == 2 }),
                  member.number("permissions") == 3841, actor.canEditPermissions(member, roles: roles),
                  !actor.canEditPermissions(owner, roles: roles), !actor.canOverride("role", id: 2)
            else { throw Failure(step: "owner role boundaries") }
            let delegate = Account(id: 9, avatarAssetId: nil, equipment: nil, username: "tester", nickname: "管理",
                                   bio: "", permissions: actor.permissions, level: 0, xp: 0, roles: [1, 3])
            guard !delegate.canEditPermissions(member, roles: roles), !delegate.canOverride("role", id: 1),
                  !delegate.canEditPermissions(owner, roles: roles) else { throw Failure(step: "delegated role boundaries") }
            for mask in ["1793", "3841"] {
                let body: Fields = ["name": member.text("name"), "priority": 0, "metadata": member.object("metadata"),
                                    "permissions": mask]
                _ = try await request(["kind": "role", "id": member.id, "body": body])
                let updated = try await request(action).items("roles").first { $0.id == 1 }
                guard updated?.number("permissions") == Int64(mask), model.room?.session == session,
                      model.room?.udp == true else { throw Failure(step: "default member permissions and voice") }
            }
        }
        if state.number("schema") >= 16 {
            let releases = try await request(["kind": "releases"])
            guard releases.raw["history"] is [Fields], releases.items("items").isEmpty else { throw Failure(step: "release catalog") }
        }
        if state.number("schema") >= 15, FileManager.default.fileExists(atPath: base.appending(path: "welcome.wasm").path) {
            let session = model.room?.session
            let catalogue = try await request(["kind": "extensions", "plugins": false])
            guard !Entry(raw: catalogue.object("options")).items("events").isEmpty else { throw Failure(step: "bot options") }
            let bot: Fields = ["name": "iOS bot", "valid_days": 1, "scope": ["events": ["account.registered"]]]
            let created = try await request(["kind": "create_bot", "body": bot])
            guard model.admin.secret != nil, created.raw["token"] == nil else { throw Failure(step: "bot isolation") }
            model.admin.hideSecrets()
            _ = try await request(["kind": "rotate_bot", "id": created.id, "revision": 1, "valid_days": 2])
            guard model.admin.secret != nil else { throw Failure(step: "bot rotation") }
            model.admin.hideSecrets()
            _ = try await request(["kind": "revoke_bot", "id": created.id])
            let file = try await ModuleFile.read(base.appending(path: "welcome.wasm"))
            let scope = ["events": ["account.registered"], "capabilities": ["profile", "key_value"]]
            let manifest: Fields = ["abi": 1, "version": "1.0.0", "scope": scope, "sha256": file.digest]
            let module: Fields = ["manifest": manifest, "name": "iOS guest", "revision": 0, "module": file.encoded]
            let plugin = try await request(["kind": "save_plugin", "body": module])
            let items = try await request(["kind": "extensions", "plugins": true])
            guard items.items("items").contains(where: { $0.id == plugin.id && $0.flag("enabled") }) else { throw Failure(step: "guest list") }
            for (index, action) in ["reload", "disable", "enable", "uninstall"].enumerated() {
                _ = try await request(["kind": "plugin", "id": plugin.id, "revision": index + 1, "action": action])
            }
            guard model.room?.session == session, model.room?.udp == true else { throw Failure(step: "voice during plugin changes") }
        }
        if state.number("schema") >= 14 {
            let old = try await request(["kind": "client_config"])
            let revision = old.number("revision")
            guard old.items("rules").isEmpty, let session = model.room?.session else { throw Failure(step: "config fixture") }
            let changes: [Fields] = [["id": "ios-preview", "target": ["kind": "platform", "platform": "ios"],
                                      "settings": ["welcome": "周末联赛", "font": "rounded"]]]
            let preview = try await request(["kind": "preview_config", "body": ["rules": changes]])
            let snapshot = Entry(raw: preview.object("snapshot"))
            guard Entry(raw: snapshot.object("settings")).text("welcome") == "周末联赛", model.theme.welcome.isEmpty else {
                throw Failure(step: "config preview")
            }
            _ = try await request(["kind": "publish_config", "body": ["rules": changes, "expected_revision": revision] as Fields])
            try await wait("live config") { model.theme.welcome == "周末联赛" && model.theme.font == "rounded" }
            _ = try await request(["kind": "restore_config", "revision": revision, "expected_revision": revision + 1])
            try await wait("rollback") { model.theme.welcome.isEmpty && model.theme.revision == Int(revision + 2) }
            guard model.room?.session == session, model.room?.udp == true else { throw Failure(step: "voice during config") }
        }
        let invite = try await request(["kind": "invite", "label": "设备测试", "max_uses": 1, "hours": 1])
        guard model.admin.secret != nil else { throw Failure(step: "invitation") }
        model.admin.hideSecrets()
        _ = try await request(["kind": "revoke_invite", "id": invite.id])
        let list = try await request(["kind": "list", "resource": "invites"])
        guard list.items("invites").contains(where: { $0.id == invite.id && $0.flag("revoked") }) else {
            throw Failure(step: "revoke invitation")
        }
        let role = try await request(["kind": "role", "body": ["name": "论坛编辑", "priority": 30, "permissions": "1024"]])
        let users = try await request(["kind": "list", "resource": "users"])
        guard let target = users.items("users").first(where: { $0.id != model.account?.id }) else { throw Failure(step: "member") }
        _ = try await request(["kind": "assign", "user": target.id, "role": role.id, "grant": true])
        _ = try await request(["kind": "level", "id": target.id, "body": ["level": 5, "xp": 320]])
        let updated = try await request(["kind": "list", "resource": "users", "q": String(target.id)])
        guard updated.items("users").contains(where: { $0.id == target.id && $0.number("level") == 5 && $0.number("xp") == 320 }) else { throw Failure(step: "level") }
        var policy: Fields = ["scope": "channel", "resource": 0, "subject": "role", "subject_id": role.id,
                              "allow": "0", "deny": "512"]
        _ = try await request(["kind": "override", "body": policy])
        let rules = try await request(["kind": "list", "resource": "overrides"])
        guard rules.items("overrides").contains(where: { $0.number("subject_id") == role.id && $0.number("deny") == 512 }) else {
            throw Failure(step: "channel deny")
        }
        policy["deny"] = "0"
        _ = try await request(["kind": "override", "body": policy])
        _ = try await request(["kind": "assign", "user": target.id, "role": role.id, "grant": false])
        for operation in ["disable", "enable", "signout", "reset"] {
            let result = try await request(["kind": "account", "action": operation, "id": target.id])
            if operation == "reset" {
                guard result.raw["resetCode"] == nil, model.admin.secret?.title == "密码重置码",
                      model.admin.secret?.value.isEmpty == false else { throw Failure(step: "reset") }
                model.admin.hideSecrets()
            }
            let page = try await request(["kind": "list", "resource": "users", "q": String(target.id)])
            guard let item = page.items("users").first(where: { $0.id == target.id }),
                  item.flag("disabled") == (operation == "disable") else { throw Failure(step: "member state") }
        }
        let badge = try await request(["kind": "cosmetic", "body": ["kind": "badge", "name": "集结",
            "asset": ["static_key": "tests/rally.webp", "static_format": "webp", "width": 64, "height": 64]]])
        let grant = try await request(["kind": "grant", "user": target.id, "cosmetic_id": badge.id])
        let inventory = try await request(["kind": "list", "resource": "grants", "user": target.id])
        guard inventory.items("grants").contains(where: { $0.id == grant.id }) else { throw Failure(step: "grant") }
        _ = try await request(["kind": "revoke_grant", "id": grant.id])
        let after = try await request(["kind": "list", "resource": "grants", "user": target.id])
        guard !after.items("grants").contains(where: { $0.id == grant.id }) else { throw Failure(step: "revoke grant") }
        if screenshot {
            model.showAdmin = true
            try await wait("admin sheet") { adminVisible }
            try "ready".write(to: base.appending(path: "manager"), atomically: true, encoding: .utf8)
            try await wait("admin captured") {
                FileManager.default.fileExists(atPath: base.appending(path: "manager-captured").path)
            }
            model.showAdmin = false
            try await wait("admin dismissal") { !adminVisible }
        }
        guard let source = model.selected else { throw Failure(step: "current channel") }
        let recipients = model.recipients
        recipients.search(String(target.id), inChannel: true)
        try await wait("mention target") { recipients.items.contains { $0.member == target.id } }
        guard let contact = recipients.items.first(where: { $0.member == target.id }) else { throw Failure(step: "target") }
        let saved = model.draft
        var message = Draft()
        let chosen = message.bind(contact.name, to: contact.token)
        message.text = chosen + " **集合** *时间* ~~原定~~ `20:00`"
        guard message.wire.hasPrefix(contact.token + " "), !message.wire.contains(Draft.end) else { throw Failure(step: "mention wire") }
        model.draft = message
        model.submit()
        try await wait("mention and rich marks") {
            guard let runs = model.timeline?.messages.last?.content?.runs, model.draft.pending == nil else { return false }
            return runs.first?.mention?.id == target.id && runs.contains { $0.bold == true }
                && runs.contains { $0.italic == true } && runs.contains { $0.strike == true } && runs.contains { $0.code == true }
        }
        model.draft = saved
        recipients.search(String(target.id), inChannel: false)
        try await wait("direct target") { recipients.items.first?.member == target.id }
        recipients.start(target.id)
        try await wait("direct conversation") { model.selected?.direct == true && model.timeline?.access.send == true }
        model.draft = Draft(text: "私聊测试")
        model.submit()
        try await wait("direct message") { model.timeline?.messages.last?.content?.text == "私聊测试" && model.draft.pending == nil }
        model.browse(source)
        try await wait("restored channel draft") { model.timeline?.channel.instance == source.instance && model.draft.id == saved.id }
        model.send("create_forum", ["name": "战术讨论"])
        try await wait("new forum") { model.places?.contains { $0.forum } == true }
        guard let forum = model.places?.first(where: \.forum), !forum.canJoin else { throw Failure(step: "forum gate") }
        let call = model.room?.session
        model.browse(forum)
        try await wait("forum home") { model.timeline?.access.createTopic == true && model.timeline?.access.send == false }
        model.draft = Draft(text: "**这周六**，大家几点能到？", title: "训练时间", tags: "集合 联赛")
        model.submit()
        try await wait("topic") { model.timeline?.topics.first?.title == "训练时间" && model.draft.pending == nil }
        guard let topic = model.timeline?.topics.first else { throw Failure(step: "topic detail") }
        model.browse(forum, topic: topic.id)
        try await wait("topic detail") {
            visibleTopic == topic.id && model.timeline?.topic?.id == topic.id && model.timeline?.access.send == true
        }
        model.draft = Draft(text: "晚上八点！")
        model.submit()
        try await wait("reply") { model.timeline?.topic?.replies == 1 && model.draft.pending == nil }
        guard model.timeline?.messages.map(\.floor) == [1, 2] else { throw Failure(step: "floor order") }
        if screenshot {
            try "ready".write(to: base.appending(path: "thread"), atomically: true, encoding: .utf8)
            try await Task.sleep(for: .seconds(2))
        }
        _ = model.messageAction(["kind": "topic_settings", "id": topic.id, "settings": ["pinned": true, "locked": true]])
        try await wait("lock topic") { model.timeline?.topic?.locked == true && model.timeline?.access.send == false }
        model.browse(forum)
        // The list can load while iOS is still popping the previous detail.
        // Wait for that screen to leave before opening the same topic again.
        try await wait("pin topic") { visibleTopic == nil && model.timeline?.topics.first?.pinned == true }
        guard model.room?.session == call, model.timeline?.messages.isEmpty == true else { throw Failure(step: "forum voice") }
        if screenshot {
            try "ready".write(to: base.appending(path: "forum"), atomically: true, encoding: .utf8)
            try await Task.sleep(for: .seconds(2))
        }
        model.browse(forum, topic: topic.id)
        try await wait("open pinned topic") { visibleTopic == topic.id && model.timeline?.topic?.id == topic.id }
        _ = model.messageAction(["kind": "topic_settings", "id": topic.id, "settings": ["archived": true]])
        try await wait("archive topic") { model.timeline?.topic?.archived == true }
        _ = model.messageAction(["kind": "withdraw", "id": topic.id])
        try await wait("removed topic") {
            model.timeline?.topic == nil && model.timeline?.topics.isEmpty == true && model.timeline?.channel.id == forum.id
        }
    }

    static func runIfRequested(_ model: Model) {
        let env = ProcessInfo.processInfo.environment
        guard !started, env["RBLE_SMOKE"] == "1", let path = env["RBLE_LOCAL_TEST"] else { return }
        started = true
        let base = URL(filePath: path, directoryHint: .isDirectory)
        let admin = env["RBLE_SMOKE_OWNER"] == "1"
        Task {
            var status = "FAIL setup"
            defer { try? status.write(to: base.appending(path: "result"), atomically: true, encoding: .utf8) }
            do {
                if env["RBLE_SMOKE_DECORATIONS"] == "1" {
                    try checkDecorations()
                    status = "PASS compact titles and nine-slice"
                    return
                }
                let sample = Data(#"{"title":[{"id":1,"label":"👩‍💻 队长"}],"badge":[{"id":2,"label":"首发"},{"id":3},{"id":4,"label":"控制\u0007字符"}]}"#.utf8)
                let equipment = try JSONDecoder().decode(Equipment.self, from: sample)
                guard equipment.nameplate == "👩‍💻 队长", equipment.badges.map(\.id) == [2] else {
                    throw Failure(step: "public appearance")
                }
                try await wait("bootstrap") { model.host == "127.0.0.1" && !model.protected }
                try presentation()
                try await permissions()
                guard try await AudioSession.checkSpeakerProfile() else { throw Failure(step: "duplex speaker configuration") }
                let checks = model.checks
                checks.open()
                checks.network()
                let cancelled = checks.request
                model.protect(true)
                guard checks.mode == .idle, checks.request != cancelled else { throw Failure(step: "cancel") }
                model.protect(false)
                checks.network()
                let stale = Data(#"{"type":"sound_check","request":0,"state":{"phase":"playing","progress":50,"level":75}}"#.utf8)
                model.receive(stale)
                guard checks.sample == nil && checks.mode == .network else { throw Failure(step: "stale") }
                try await wait("connection") { checks.report?.request == checks.request }
                guard let report = checks.report, report.voice.ok, report.accounts.ok, report.udp?.ok == true,
                      model.account == nil, model.room == nil else { throw Failure(step: "anonymous") }
                if env["RBLE_SCREENSHOT"] == "1", !admin {
                    try "ready".write(to: base.appending(path: "checked"), atomically: true, encoding: .utf8)
                    try await Task.sleep(for: .seconds(2))
                }
                checks.presented = false
                try await Task.sleep(for: .milliseconds(500))
                let secret = base.appending(path: "login.local")
                let value = try String(contentsOf: secret, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)
                try FileManager.default.removeItem(at: secret)
                let uuid = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
                var fields: [String: Any] = ["host": "127.0.0.1", "remember": false]
                if admin {
                    fields["username"] = "local_test_owner"
                    fields["password"] = value
                } else {
                    fields["username"] = "ios_\(uuid.prefix(16))"
                    fields["password"] = UUID().uuidString
                    fields["invite"] = value
                }
                model.send("login", fields)
                fields.removeAll()
                try await wait("account") { model.account != nil && model.online }
                guard let user = model.account, user.canManageChannels == admin,
                      user.canReadConnections == admin else { throw Failure(step: "roles") }
                if admin && env["RBLE_ORNAMENTS"] == "1" { try await ornaments(model, base: base) }
                if !admin {
                    model.send("profile", ["nickname": "云雀 🎙️", "bio": "语音联调"])
                    try await wait("profile") { model.account?.nickname == "云雀 🎙️" }
                    model.loadHistory(user.id + 1)
                    guard model.historyTarget == nil else { throw Failure(step: "privacy") }
                }
                try await wait("directory before voice") { model.places?.contains { $0.id == 0 && $0.canBrowse } == true }
                guard let firstPlace = model.places?.first(where: { $0.id == 0 }), !model.connected else { throw Failure(step: "home") }
                if env["RBLE_SCREENSHOT"] == "1" {
                    model.clearMessage()
                    try "ready".write(to: base.appending(path: "home"), atomically: true, encoding: .utf8)
                    try await Task.sleep(for: .seconds(2))
                }
                model.browse(firstPlace)
                try await wait("messages before voice") { model.timeline?.access.send == true }
                if env["RBLE_SCREENSHOT"] == "1" {
                    // The same conversation before and after joining must keep its frame.
                    model.draft = Draft(text: "集合说明 https://rble.example/guide 和 tg://resolve?domain=rble")
                    model.submit()
                    try await wait("detected links") {
                        model.draft.pending == nil && model.timeline?.messages.last?.content?.runs.compactMap(\.url)
                            == ["https://rble.example/guide", "tg://resolve?domain=rble"]
                    }
                    try "ready".write(to: base.appending(path: "chat"), atomically: true, encoding: .utf8)
                    try await wait("chat screenshot") { FileManager.default.fileExists(atPath: base.appending(path: "chat-captured").path) }
                }
                try interruptions(model)
                let switchApps = env["RBLE_SWITCH_APPS"] == "1"
                model.audio.muted = true
                model.audio.deaf = !switchApps
                model.audio.pushToTalk = true
                model.configure()
                let expire = env["RBLE_EXPIRE"] == "1"
                model.join(expire ? 101 : nil)
                try await wait("udp") { model.room?.udp == true && model.timeline?.access.send == true }
                guard let visit = model.visit, visit.count == model.room?.participants.count,
                      visit.channel == model.room?.current else { throw Failure(step: "visit") }
                if env["RBLE_SCREENSHOT"] == "1" {
                    try "ready".write(to: base.appending(path: "joined"), atomically: true, encoding: .utf8)
                    try await wait("call screenshot") { FileManager.default.fileExists(atPath: base.appending(path: "joined-captured").path) }
                }
                let verifyActivity = env["RBLE_LIVE_ACTIVITY"] == "1"
                if verifyActivity {
                    guard ActivityAuthorizationInfo().areActivitiesEnabled else { throw Failure(step: "live activity disabled") }
                    try await wait("live activity") {
                        let calls = Activity<VoiceAttributes>.activities
                        guard calls.count == 1, let state = calls.first?.content.state else { return false }
                        return state.name == visit.name && state.members == visit.count && state.phase == .connected
                    }
                }
                if env["RBLE_MEDIA"] == "1" { try await media(model, base: base) }
                if switchApps { try await backgroundCall(model, base: base, expire: expire) }
                model.send("diagnostics")
                try await wait("network timings") { model.quality?.udpRttMs != nil }
                model.send("tunnel", ["enabled": true])
                try await wait("tcp") { model.room?.udp == false }
                model.send("tunnel", ["enabled": false])
                try await wait("udp restore") { model.room?.udp == true }
                guard model.visit?.entered == visit.entered else { throw Failure(step: "visit reset") }
                model.send("reopen_audio")
                model.loadHistory(user.id)
                try await wait("history") { !model.history.isEmpty }
                model.protect(true)
                model.loadHistory(user.id)
                guard model.history.isEmpty, model.historyTarget == nil, !model.pressing else { throw Failure(step: "privacy") }
                model.protect(false)
                model.send("devices")
                try await wait("devices") { model.sessions.contains { $0.current && $0.platform == "ios" } }
                if admin {
                    model.send("admin_directory")
                    try await wait("directory") { model.directory?.channels.isEmpty == false }
                    guard let key = model.directory?.channels.first?.instance else { throw Failure(step: "directory") }
                    model.send("channel_profile", ["instance": key])
                    try await wait("admin") { model.channel?.instance == key }
                }
                model.draft = Draft(text: "**晚上好**，一起聊聊？ 🎮")
                model.submit()
                try await wait("rich text") {
                    model.draft.pending == nil && model.timeline?.messages.last?.author == user.id &&
                    model.timeline?.messages.last?.content?.runs.first?.bold == true
                }
                guard let first = model.timeline?.messages.last else { throw Failure(step: "first") }
                let navigation = env["RBLE_NAVIGATION"] == "1"
                if navigation {
                    model.draft = Draft(text: (1...52).map { "翻阅历史 · 第 \($0) 行" }.joined(separator: "\n"))
                    model.submit()
                    try await wait("scrollback") {
                        model.draft.pending == nil && model.timeline?.messages.last?.id != first.id
                    }
                }
                model.draft = Draft(text: "收到！", replyingTo: first.id)
                model.submit()
                try await wait("quote") { model.draft.pending == nil && model.timeline?.messages.last?.quote?.id == first.id }
                guard let reply = model.timeline?.messages.last else { throw Failure(step: "reply") }
                if navigation {
                    try await wait("sent visible") { latestVisible == reply.id }
                    guard model.messageAction(["kind": "locate", "id": first.id, "origin": reply.id]) else {
                        throw Failure(step: "locate request")
                    }
                    try await wait("source visible") { located == first.id }
                    if env["RBLE_SCREENSHOT"] == "1" {
                        try "ready".write(to: base.appending(path: "located"), atomically: true, encoding: .utf8)
                        try await wait("navigation screenshot") {
                            FileManager.default.fileExists(atPath: base.appending(path: "located-captured").path)
                        }
                    }
                    guard model.quoteTrail == [reply.id] else { throw Failure(step: "first return") }
                    model.returnToQuote()
                    try await wait("return visible") { located == reply.id }
                    model.draft = Draft(text: "二层引用", replyingTo: reply.id)
                    model.submit()
                    try await wait("nested quote") {
                        model.draft.pending == nil && model.timeline?.messages.last?.quote?.id == reply.id
                    }
                    guard let nested = model.timeline?.messages.last?.id else { throw Failure(step: "nested id") }
                    try await wait("nested sent visible") { latestVisible == nested }
                    _ = model.messageAction(["kind": "locate", "id": reply.id, "origin": nested])
                    try await wait("nested start") { model.quoteTrail == [nested] && located == reply.id && model.messagePosition == nil }
                    _ = model.messageAction(["kind": "locate", "id": first.id, "origin": reply.id])
                    try await wait("nested first") { model.quoteTrail == [nested, reply.id] && located == first.id }
                    model.returnToQuote()
                    try await wait("nested return") { model.quoteTrail == [nested] && located == reply.id }
                    model.returnToQuote()
                    try await wait("nested final") { model.quoteTrail.isEmpty && located == nested && model.messagePosition == nil }
                    model.draft.text = "查找时保留"
                    model.finding = true
                    model.findText = "晚上好，一起聊聊"
                    try await wait("find across formatting") { model.match?.selected == first.id && located == first.id }
                    if env["RBLE_SCREENSHOT"] == "1" {
                        try "ready".write(to: base.appending(path: "find"), atomically: true, encoding: .utf8)
                        try await wait("find screenshot") {
                            FileManager.default.fileExists(atPath: base.appending(path: "find-captured").path)
                        }
                    }
                    model.findText = "二层引用"
                    try await wait("find quote") { model.match?.selected == nested }
                    _ = model.messageAction(["kind": "withdraw", "id": nested])
                    try await wait("remove search result") { model.match?.selected == nil && model.match?.jump == false }
                    model.findText = "不存在\(uuid)"
                    try await wait("find empty") { model.match?.total == 0 }
                    model.closeFind()
                    guard model.match == nil, model.findText.isEmpty, model.draft.text == "查找时保留" else {
                        throw Failure(step: "find draft")
                    }
                    guard let other = model.places?.first(where: { $0.id == 101 && $0.canBrowse }),
                          let tall = model.timeline?.messages.last(where: { $0.author == user.id &&
                              $0.content?.text.hasPrefix("翻阅历史") == true }) else { throw Failure(step: "reading setup") }
                    try await Task.sleep(for: .milliseconds(500))
                    remembered = nil
                    restored = nil
                    _ = model.messageAction(["kind": "locate", "id": tall.id])
                    try await wait("remember long post") { remembered == tall.id }
                    try await wait("remember paragraph") { abs(rememberedOffset - 500) < 30 }
                    let offset = rememberedOffset
                    model.browse(other)
                    try await wait("second conversation") { model.timeline?.channel.id == other.id }
                    guard model.draft.text.isEmpty, model.hasDraft(in: firstPlace.instance),
                          !model.hasDraft(in: firstPlace.instance, topic: tall.id), !model.hasDraft(in: other.instance)
                    else { throw Failure(step: "draft in other channel") }
                    remembered = nil
                    model.browse(firstPlace)
                    try await wait("restore reader") { restored == tall.id }
                    try await wait("restore long post") { remembered == tall.id }
                    try await wait("visible paragraph") { remembered == tall.id && abs(rememberedOffset - offset) < 30 }
                    guard model.draft.text == "查找时保留" else { throw Failure(step: "reading lost draft") }
                    guard model.visit?.entered == visit.entered else { throw Failure(step: "navigation changed call") }
                }
                model.draft = Draft(text: "我来了！ 👋", editing: reply.id)
                model.submit()
                try await wait("edit") { model.draft.pending == nil && model.timeline?.messages.first(where: { $0.id == reply.id })?.content?.text == "我来了！ 👋" }
                guard !model.hasDraft(in: firstPlace.instance) else { throw Failure(step: "draft after submit") }
                if admin {
                    _ = model.messageAction(["kind": "pin", "id": first.id, "pinned": true])
                    try await wait("pin") { model.timeline?.pins.contains { $0.id == first.id } == true }
                }
                try "ready".write(to: base.appending(path: "room"), atomically: true, encoding: .utf8)
                if env["RBLE_SCREENSHOT"] == "1" { try await Task.sleep(for: .seconds(3)) }
                _ = model.messageAction(["kind": "withdraw", "id": first.id])
                try await wait("withdraw") {
                    model.timeline?.messages.contains { $0.id == reply.id && $0.quote?.id == first.id && $0.quote?.summary == nil } == true &&
                    model.timeline?.pins.contains { $0.id == first.id } == false
                }
                _ = model.messageAction(["kind": "withdraw", "id": reply.id])
                try await wait("retract") { model.timeline?.messages.contains { $0.id == reply.id && $0.content == nil } == true }
                model.draft.text = "频道草稿"
                let target: UInt32 = model.room?.current == 101 ? 0 : 101
                model.join(target)
                try await wait("switch") { model.room?.current == target && model.timeline?.channel.id == firstPlace.id }
                guard model.visit?.channel == target, model.visit?.entered != visit.entered else { throw Failure(step: "visit move") }
                if verifyActivity {
                    try await wait("activity move") {
                        Activity<VoiceAttributes>.activities.first?.content.state.name == model.visit?.name
                    }
                    model.liveEnabled = false
                    try await wait("activity privacy") { Activity<VoiceAttributes>.activities.isEmpty }
                    model.liveEnabled = true
                    try await wait("activity restart") { Activity<VoiceAttributes>.activities.count == 1 }
                }
                guard model.audio.muted, model.audio.deaf, model.audio.pushToTalk, model.draft.text == "频道草稿",
                      model.history.isEmpty else { throw Failure(step: "state") }
                if admin && env["RBLE_MEDIA"] == "1" {
                    try await administration(model, base: base, screenshot: env["RBLE_SCREENSHOT"] == "1")
                }
                let transfer = admin && env["RBLE_MEDIA"] == "1"
                let document = base.appending(path: "任意格式.rblefixture")
                let documentData = Data("语音优先".utf8)
                if transfer {
                    try documentData.write(to: document)
                    let library = model.library
                    library.browse(nil)
                    try await wait("server folders") { library.page?.folders.contains { $0.instance == firstPlace.instance } == true }
                    library.browse(firstPlace.instance)
                    try await wait("channel folder") { library.page?.current?.canUpload == true }
                    let session = model.room?.session
                    library.upload(document, in: firstPlace.instance)
                    try await wait("upload during call") { !library.busy }
                    library.refresh()
                    try await wait("uploaded file") { library.page?.files.contains { $0.name == document.lastPathComponent } == true }
                    guard let file = library.page?.files.first(where: { $0.name == document.lastPathComponent }) else { throw Failure(step: "file") }
                    library.download(file)
                    try await wait("download ready") { library.export != nil && !library.busy }
                    guard let path = library.export?.url, try Data(contentsOf: path) == documentData else { throw Failure(step: "download integrity") }
                    library.remove(file)
                    try await wait("file removed") { !library.busy }
                    guard let session, model.room?.session == session, model.room?.udp == true else {
                        throw Failure(step: "file transfer interrupted call")
                    }
                }
                model.leave()
                try await wait("leave") { !model.connected && model.phase == "offline" && model.visit == nil }
                if verifyActivity { try await wait("activity close") { Activity<VoiceAttributes>.activities.isEmpty } }
                model.send("logout")
                try await wait("logout") { model.account == nil && model.sessions.isEmpty }
                status = "PASS"
            } catch let error as Failure {
                status = "FAIL \(error.step)"
                if model.account != nil { model.send("logout") }
            } catch {
                if model.account != nil { model.send("logout") }
            }
        }
    }
}
#endif
