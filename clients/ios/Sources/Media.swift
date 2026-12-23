import CoreTransferable
import ImageIO
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

struct Attachment: Codable, Hashable {
    let kind: String
    var uploadId: Int64?
    var url: String?
    var video: Bool { kind == "video" || kind == "external_video" }
    var target: PictureKey? {
        guard let uploadId, kind == "image" || kind == "video" else { return nil }
        return PictureKey(kind: kind, id: uploadId)
    }
}

/// Read-only layout metadata. The upload reference sent when editing stays unchanged.
struct PhotoSize: Decodable {
    let uploadId: Int64
    let width, height: Int

    var layout: CGSize? {
        guard (1...8192).contains(width), (1...8192).contains(height) else { return nil }
        let aspect = min(6, max(0.2, CGFloat(width) / CGFloat(height)))
        let w = min(300, max(52, CGFloat(width)), 272 * aspect)
        return CGSize(width: w, height: w / aspect)
    }
}

struct PictureKey: Codable, Hashable {
    let kind: String
    let id: Int64
}

struct ImportedCosmetic: Decodable {
    struct Asset: Decodable {
        let staticKey, staticFormat: String
        let animatedKey, animatedFormat: String?
        let width, height: Int
        struct Render: Decodable { let durationMs: Int? }
        let render: Render
    }
    let asset: Asset
    let preview: String?
}

struct MediaUpdate: Decodable {
    let iconUploadId: Int64?
    let cosmetic: ImportedCosmetic?
    let kind: String
    let enabled, success: Bool?
    let bytes: Int64?
    let request, path: String?
    let video: Bool?
    struct Progress: Decodable { let done, total: UInt64 }
    let state: Progress?
    let target: PictureKey?
    let key: DecorationKey?
    let artwork: Decoration?
    let attachment: Attachment?
    let uploadId: Int64?
}

func webLink(_ raw: String) -> URL? {
    guard raw.utf8.count <= 2048, !raw.contains("\\"),
          !raw.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains),
          let url = URL(string: raw), let scheme = url.scheme?.lowercased(),
          ["http", "https"].contains(scheme), url.host != nil,
          url.user == nil, url.password == nil else { return nil }
    return url
}

// The system only grants access during the import callback. Work from a
// private copy, with a per-selection owner that survives until Rust is done.
nonisolated final class PickedMedia: Transferable, Sendable {
    let directory, source: URL
    let movie: Bool
    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .image) { try Self($0.file, movie: false) }
        FileRepresentation(importedContentType: .movie) { try Self($0.file, movie: true) }
    }
    init(_ file: URL, movie: Bool) throws {
        let values = try file.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey, .isSymbolicLinkKey])
        guard values.isRegularFile == true, values.isSymbolicLink != true, let length = values.fileSize,
              (1...(movie ? 256 : 64) * 1024 * 1024).contains(length) else { throw CocoaError(.fileReadTooLarge) }
        let folder = FileManager.default.temporaryDirectory.appending(path: "rble-\(UUID().uuidString)", directoryHint: .isDirectory)
        let path = folder.appending(path: movie ? "input.mov" : "input.image")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
        do { try FileManager.default.copyItem(at: file, to: path) }
        catch { try? FileManager.default.removeItem(at: folder); throw error }
        self.movie = movie
        directory = folder
        source = path
    }
    deinit { try? FileManager.default.removeItem(at: directory) }

    @concurrent static func cosmetic(_ url: URL) async throws -> PickedMedia {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        guard let bytes = try url.resourceValues(forKeys: [.fileSizeKey]).fileSize, bytes <= 32 * 1024 * 1024 else {
            throw CocoaError(.fileReadTooLarge)
        }
        return try PickedMedia(url, movie: false)
    }

    @concurrent func photo() async throws -> CGImage {
        try Task.checkCancellation()
        let opts: [CFString: Any] = [kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceThumbnailMaxPixelSize: 2560, kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true]
        guard !movie, let src = CGImageSourceCreateWithURL(source as CFURL, nil),
              let image = CGImageSourceCreateThumbnailAtIndex(src, 0, opts as CFDictionary) else {
            throw CocoaError(.fileReadCorruptFile)
        }
        return image
    }

    @concurrent func prepare(cropped: CGImage? = nil) async throws -> ClipEncoder.Prepared {
        try Task.checkCancellation()
        if movie { return try await ClipEncoder.prepare(source, in: directory) }
        let image: CGImage
        if let cropped { image = cropped } else { image = try await photo() }
        let output = directory.appending(path: "photo.png")
        try Task.checkCancellation()
        try ClipEncoder.write(image, to: output)
        return ClipEncoder.Prepared(path: output.path)
    }
}

@Observable final class MediaFiles {
    @ObservationIgnored private unowned let model: Model
    private(set) var enabled = false
    private(set) var cacheBytes: Int64?
    private(set) var checkingCache = false

    func mediaCache(clear: Bool = false) {
        guard !checkingCache else { return }
        checkingCache = action(["kind": "cache", "clear": clear])
    }
    var canAvatar: Bool { enabled && model.account?.has(11) == true }
    private(set) var uploading = false
    private(set) var changingAvatar = false
    @ObservationIgnored private var receivedIcon: ((Int64) -> Void)?
    @ObservationIgnored private var imported: ((ImportedCosmetic) -> Void)?
    private(set) var importingArt = false
    var busy: Bool { uploading || changingAvatar || importingArt }
    @ObservationIgnored private var item: PickedMedia?
    @ObservationIgnored private var remaining: [PhotosPickerItem] = []
    @ObservationIgnored private var preparation: Task<Void, Never>?
    @ObservationIgnored private var request: String?
    // Small metadata entries only. Pixel buffers live in ThemeArtwork's NSCache.
    @ObservationIgnored private var artwork = [DecorationKey: Decoration]()
    @ObservationIgnored private var ornaments = [DecorationKey: [CheckedContinuation<Decoration?, Never>]]()
    @ObservationIgnored private var waiting = [PictureKey: [CheckedContinuation<String?, Never>]]()
    private(set) var opening: Int64?
    private(set) var progress: Double?
    private(set) var opened: (id: Int64, url: URL, video: Bool)?
    private(set) var forwarding: UInt32?
    init(_ model: Model) { self.model = model }

    private func action(_ details: [String: Any]) -> Bool { model.send("media", ["action": details]) }
    var allowFile: Bool {
        !busy && model.timeline?.access.upload == true && model.draft.pending == nil &&
        (model.timeline?.access.send == true || (model.selected?.forum == true && model.timeline?.access.createTopic == true)) && model.draft.attachments.count < 4
    }

    func receive(_ event: MediaUpdate) {
        switch event.kind {
        case "cache":
            checkingCache = false
            cacheBytes = event.bytes
        case "ready":
            enabled = event.enabled == true
        case "done":
            guard let request, request == event.request else { return }
            if event.success == true, let id = event.iconUploadId, id > 0, model.account?.canManageChannels == true {
                receivedIcon?(id)
            }
            if importingArt, model.account?.has(5) == true, event.success == true, let art = event.cosmetic {
                imported?(art)
            }
            if uploading, event.success == true, let attachment = event.attachment {
                append(attachment)
                let next = remaining
                finish()
                if !next.isEmpty { pick(next, avatar: false) }
            } else { finish() }
        case "decoration":
            guard let key = event.key else { return }
            guard let callbacks = ornaments.removeValue(forKey: key) else { return }
            if let skin = event.artwork {
                if artwork.count >= 256, let first = artwork.keys.first { artwork[first] = nil }
                artwork[key] = skin
            }
            callbacks.forEach { $0.resume(returning: event.artwork) }
        case "preview":
            guard let key = event.target else { return }
            waiting.removeValue(forKey: key)?.forEach { $0.resume(returning: event.path) }
        case "loading":
            if opening == event.uploadId, let state = event.state, state.total > 0 {
                progress = min(1, Double(state.done) / Double(state.total))
            }
        case "open":
            guard let id = opening, id == event.uploadId else { return }
            if let path = event.path, path.hasPrefix("/"), let video = event.video {
                opened = (id, URL(fileURLWithPath: path), video)
            } else { close() }
        default: break
        }
    }

    func open(_ id: Int64) {
        close()
        if action(["kind": "open", "upload_id": id]) { opening = id }
    }

    func close() {
        if let opening, model.account != nil { _ = action(["kind": "close", "upload_id": opening]) }
        opening = nil
        opened = nil
        progress = nil
        forwarding = nil
    }

    func forward(to place: Place) {
        guard let opened, forwarding == nil, let channel = place.id, place.canBrowse,
              !place.voiceOnly, !place.forum else { return }
        let request = UInt32.random(in: 1...UInt32.max)
        if model.send("forward", ["request": request, "upload_id": opened.id,
                                   "video": opened.video, "destination": ["instance": place.instance, "channel": channel]]) {
            forwarding = request
        }
    }

    func forwarded(_ request: UInt32, success: Bool) {
        guard request == forwarding else { return }
        forwarding = nil
        if success { close() }
    }

    func preview(_ key: PictureKey) async -> String? {
        guard enabled, !model.background, !Task.isCancelled else { return nil }
        return await withCheckedContinuation { result in
            if waiting[key] == nil && !action(["kind": "preview", "target": ["kind": key.kind, "id": key.id]]) {
                result.resume(returning: nil)
                return
            }
            waiting[key, default: []].append(result)
        }
    }
    func cachedDecoration(_ key: DecorationKey) -> Decoration? { artwork[key] }
    func decoration(_ key: DecorationKey) async -> Decoration? {
        if let cached = artwork[key] { return cached }
        guard enabled, !model.background, !Task.isCancelled else { return nil }
        return await withCheckedContinuation { reply in
            if ornaments[key] == nil && !action(["kind": "decoration", "key": [
                "asset_id": key.assetId, "revision": key.revision, "motion": key.motion] as [String: Any]]) {
                reply.resume(returning: nil)
                return
            }
            ornaments[key, default: []].append(reply)
        }
    }
    func discardPreviews(includeArtwork: Bool = true) {
        if includeArtwork {
            for callbacks in ornaments.values { callbacks.forEach { $0.resume(returning: nil) } }
            ornaments.removeAll()
            artwork.removeAll()
        }
        close()
        for callbacks in waiting.values { callbacks.forEach { $0.resume(returning: nil) } }
        waiting.removeAll()
    }

    func signOut() {
        finish()
        enabled = false
        checkingCache = false
        cacheBytes = nil
        ThemeArtwork.clear()
        discardPreviews()
    }
    func cancelDraft() { if uploading { cancel() } }
    func cancel() {
        if let request, item != nil || changingAvatar { _ = action(["kind": "cancel", "request": request]) }
        finish()
    }
    private func finish() {
        preparation?.cancel()
        preparation = nil
        item = nil
        remaining = []
        request = nil
        changingAvatar = false
        uploading = false
        receivedIcon = nil
        imported = nil
        importingArt = false
    }

    func importArt(_ url: URL, apply: @escaping (ImportedCosmetic) -> Void) {
        guard enabled, !busy, model.account?.has(5) == true else { return }
        model.clearMessage()
        let id = UUID().uuidString
        request = id
        importingArt = true
        imported = apply
        preparation = Task {
            do {
                let file = try await PickedMedia.cosmetic(url)
                guard request == id, !Task.isCancelled else { return }
                guard model.account?.has(5) == true else { finish(); return }
                item = file
                if !action(["kind": "cosmetic", "request": id, "path": file.source.path]) { finish() }
            } catch {
                guard request == id else { return }
                if !Task.isCancelled { model.error("请选择 32 MiB 以内的 PNG、JPEG、WebP 或 AWebP。") }
                finish()
            }
        }
    }
    func clearAvatar(cover: Bool = false) {
        guard canAvatar, !busy else { return }
        let id = UUID().uuidString
        if action(["kind": cover ? "cover" : "avatar", "request": id]) {
            request = id
            changingAvatar = true
        }
    }
    private func append(_ file: Attachment) {
        guard model.draft.attachments.count < 4, !model.draft.attachments.contains(file) else {
            model.error("附件重复或已达到 4 个。")
            return
        }
        model.draft.attachments.append(file)
        model.draft.changedFiles = true
    }
    func remove(_ file: Attachment) {
        model.draft.attachments.removeAll { $0 == file }
        model.draft.changedFiles = true
    }

    // Load only one asset from Photos at a time. Changing draft, cancelling
    // or signing out discards the rest of the selection along with this item.
    private func canPick(_ avatar: Bool, _ instance: String?) -> Bool {
        if let instance {
            return avatar && model.account?.canManageChannels == true && model.channel?.instance == instance
        }
        return avatar ? canAvatar : allowFile
    }
    func pick(_ items: [PhotosPickerItem], avatar: Bool, cover: Bool = false,
              instance: String? = nil, receive: ((Int64) -> Void)? = nil) {
        guard enabled, !busy, let first = items.first, canPick(avatar, instance) else { return }
        guard items.count <= (avatar ? 1 : 4 - model.draft.attachments.count) else {
            model.error("每条消息最多 4 个附件。")
            return
        }
        remaining = Array(items.dropFirst())
        pick(avatar: avatar, cover: cover, instance: instance, receive: receive) {
            try await first.loadTransferable(type: PickedMedia.self)
        }
    }

    func pick(avatar: Bool, cover: Bool = false, cropped: CGImage? = nil,
              instance: String? = nil, receive: ((Int64) -> Void)? = nil,
              load: @escaping @MainActor () async throws -> PickedMedia?) {
        guard enabled, !busy, canPick(avatar, instance) else { return }
        receivedIcon = receive
        model.clearMessage()
        let id = UUID().uuidString
        let channel = model.timeline?.channel
        let draft = model.draft.id
        request = id
        uploading = !avatar
        changingAvatar = avatar
        preparation = Task {
            do {
                guard let file = try await load(), !(avatar && file.movie) else { throw CocoaError(.fileReadCorruptFile) }
                let result = try await file.prepare(cropped: cropped)
                guard request == id, !Task.isCancelled else { return }
                let kind = instance != nil ? "channel_icon" : cover ? "cover" : avatar ? "avatar" : "attach"
                var command: [String: Any] = ["kind": kind, "request": id, "path": result.path]
                if let instance {
                    guard canPick(avatar, instance) else { finish(); return }
                    command["instance"] = instance
                }
                if !avatar {
                    guard let channel, model.timeline?.channel.instance == channel.instance, model.draft.id == draft,
                          model.timeline?.access.upload == true else { finish(); return }
                    command["channel"] = channel.id
                    command["instance"] = channel.instance
                    command["video"] = file.movie
                    if let poster = result.poster {
                        command["info"] = ["poster": poster, "width": result.width,
                                           "height": result.height, "duration_ms": result.duration]
                    }
                }
                item = file
                if !action(command) { finish() }
            } catch {
                guard request == id else { return }
                if !Task.isCancelled { model.error("无法读取这项媒体。请选择照片或 256 MiB 以内的视频。") }
                finish()
            }
        }
    }
}

struct MediaPicker: View {
    @Environment(Model.self) private var model
    let avatar: Bool
    var cover = false
    var instance: String?
    var receive: ((Int64) -> Void)?
    @State private var showing = false
    @State private var selection = [PhotosPickerItem]()
    @State private var draft: UUID?
    @State private var user: Int64?
    @State private var crop: AvatarSelection?

    private struct AvatarSelection: Identifiable {
        let id = UUID()
        let item: PhotosPickerItem
        let user: Int64
        let instance: String?
    }
    var body: some View {
        let label = instance != nil ? "选择频道图片" : cover ? "更换封面" : avatar ? "更换头像" : "照片或视频"
        Button(label, systemImage: avatar && !cover && instance == nil ? "person.crop.circle" : "photo.on.rectangle") {
            draft = model.draft.id
            user = model.account?.id
            showing = true
        }
        .disabled(model.files.busy || (!avatar && (!model.files.allowFile || model.draft.attachments.count >= 4)))
        .photosPicker(isPresented: $showing, selection: $selection,
                      maxSelectionCount: avatar ? 1 : max(1, 4 - model.draft.attachments.count),
                      selectionBehavior: avatar ? .default : .ordered,
                      matching: avatar ? .images : .any(of: [.images, .videos]), preferredItemEncoding: .current)
        .onChange(of: showing ? [] : selection) { _, chosen in
            guard let first = chosen.first else { return }
            selection = []
            guard let user, user == model.account?.id, avatar || draft == model.draft.id else { return }
            if avatar && !cover {
                crop = AvatarSelection(item: first, user: user, instance: instance)
            } else {
                model.files.pick(chosen, avatar: avatar, cover: cover, instance: instance, receive: receive)
            }
        }
        .fullScreenCover(item: $crop) { choice in
            AvatarCropper(item: choice.item, channel: choice.instance != nil) { file, image in
                guard choice.user == model.account?.id, choice.instance == instance else { return }
                model.files.pick(avatar: true, cropped: image, instance: instance, receive: receive) { file }
            }
        }
    }
}

/// The preview and export use the same square in the EXIF-corrected image.
private struct AvatarCropper: View {
    @Environment(\.dismiss) private var dismiss
    let item: PhotosPickerItem
    let channel: Bool
    let confirm: (PickedMedia, CGImage) -> Void
    @State private var source: (file: PickedMedia, image: CGImage)?
    @State private var failed = false
    @State private var zoom: CGFloat = 1
    @State private var center: CGPoint?
    @GestureState private var translation = CGSize.zero
    @GestureState private var magnification: CGFloat = 1

    private func square(_ image: CGImage, zoom: CGFloat, shift: CGSize = .zero, side: CGFloat = 1) -> CGRect {
        let w = CGFloat(image.width), h = CGFloat(image.height)
        let span = max(1, (min(w, h) / min(6, max(1, zoom))).rounded())
        let scale = span / max(side, 1)
        let x = (center?.x ?? w / 2) - shift.width * scale - span / 2
        let y = (center?.y ?? h / 2) - shift.height * scale - span / 2
        return CGRect(x: max(0, min(w - span, x.rounded())), y: max(0, min(h - span, y.rounded())),
                      width: span, height: span)
    }

    private func preview(_ image: CGImage, side: CGFloat) -> some View {
        let rect = square(image, zoom: zoom * magnification, shift: translation, side: side)
        let scale = side / rect.width
        return Image(decorative: image, scale: 1).resizable()
            .frame(width: CGFloat(image.width) * scale, height: CGFloat(image.height) * scale)
            .offset(x: -rect.minX * scale, y: -rect.minY * scale)
            .frame(width: side, height: side, alignment: .topLeading)
            .clipped()
            .overlay {
                Path { path in
                    let bounds = CGRect(x: 0, y: 0, width: side, height: side)
                    path.addRect(bounds)
                    path.addEllipse(in: bounds)
                }.fill(.black.opacity(0.5), style: FillStyle(eoFill: true))
                Circle().strokeBorder(.white, lineWidth: 1.5)
            }
            .contentShape(.rect)
            .gesture(DragGesture().updating($translation) { value, delta, _ in delta = value.translation }
                .onEnded { value in
                    let result = square(image, zoom: zoom, shift: value.translation, side: side)
                    center = CGPoint(x: result.midX, y: result.midY)
                })
            .simultaneousGesture(MagnifyGesture().updating($magnification) { value, factor, _ in
                factor = value.magnification
            }.onEnded { zoom = min(6, max(1, zoom * $0.magnification)) })
    }

    var body: some View {
        NavigationStack {
            Group {
                if let source {
                    VStack(spacing: 14) {
                        GeometryReader { box in
                            preview(source.image, side: min(420, box.size.width, box.size.height))
                                .position(x: box.size.width / 2, y: box.size.height / 2)
                        }
                        HStack {
                            Image(systemName: "minus.magnifyingglass")
                            Slider(value: $zoom, in: 1...6).accessibilityLabel("头像缩放")
                            Image(systemName: "plus.magnifyingglass")
                            Button("重置") { center = nil; zoom = 1 }
                        }.frame(maxWidth: 420)
                    }.padding()
                    .onChange(of: zoom) { _, value in
                        let rect = square(source.image, zoom: value)
                        center = CGPoint(x: rect.midX, y: rect.midY)
                    }
                } else if failed {
                    ContentUnavailableView("无法读取图片", systemImage: "photo.badge.exclamationmark",
                                           description: Text("请选择 64 MiB 以内的照片。"))
                } else { ProgressView("正在读取图片") }
            }
            .navigationTitle(channel ? "裁切频道头像" : "裁切头像")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("取消") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("使用") {
                        guard let source, let image = source.image.cropping(to: square(source.image, zoom: zoom))
                        else { failed = true; self.source = nil; return }
                        dismiss()
                        confirm(source.file, image)
                    }.disabled(source == nil)
                }
            }
        }
        .task {
            do {
                guard let file = try await item.loadTransferable(type: PickedMedia.self) else {
                    throw CocoaError(.fileReadCorruptFile)
                }
                let photo = try await file.photo()
                if !Task.isCancelled { source = (file, photo) }
            } catch { if !Task.isCancelled { failed = true } }
        }
    }
}

// Only visible rows own decoded surfaces. Rust authenticates even cache hits.
struct LocalPicture: View {
    @Environment(Model.self) private var model
    let key: PictureKey
    var fill = false
    var box: CGSize?
    @State private var image: UIImage?
    var body: some View {
        Group {
            if let box {
                Color.clear.aspectRatio(box.width / box.height, contentMode: .fit)
                    .frame(maxWidth: box.width)
                    .overlay {
                        if let image {
                            Image(uiImage: image).resizable().scaledToFit()
                        } else {
                            RoundedRectangle(cornerRadius: 12).fill(.quaternary)
                                .overlay { Image(systemName: "photo").foregroundStyle(.secondary) }
                        }
                    }.clipShape(.rect(cornerRadius: 12))
            } else if let image {
                Image(uiImage: image).resizable().aspectRatio(contentMode: fill ? .fill : .fit)
            } else { Color.clear }
        }
        .task(id: !model.background && model.files.enabled ? key : nil) {
            image = nil
            guard !model.background, let path = await model.files.preview(key),
                  !Task.isCancelled, let source = UIImage(contentsOfFile: path) else { return }
            let ready = await source.byPreparingForDisplay()
            if !Task.isCancelled { image = ready }
        }
        .onDisappear { image = nil }
    }
}

struct PhotoStep: View {
    var previous = false
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: previous ? "chevron.left" : "chevron.right")
                .frame(width: 44, height: 44).contentShape(.rect)
        }
        .accessibilityLabel(previous ? "上一张" : "下一张")
    }
}

struct PhotoAlbum: View {
    @Environment(Model.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let post: Int64
    let photos: [Attachment]
    let fromPins: Bool
    @State private var index = 0
    @State private var requested = false
    @GestureState private var drag: CGFloat = 0

    private func show(_ position: Int) {
        guard let id = photos[position].target?.id else { return }
        index = position
        model.files.open(id)
        requested = model.files.opening == id
    }

    private func turn(_ step: Int) {
        withAnimation(reduceMotion ? nil : .snappy(duration: 0.19)) {
            index = (index + photos.count + step) % photos.count
        }
    }

    private func printView(_ position: Int) -> some View {
        RoundedRectangle(cornerRadius: 14).fill(Color(uiColor: .secondarySystemBackground))
            .overlay {
                Image(systemName: "photo").foregroundStyle(.secondary)
                if let key = photos[position].target {
                    LocalPicture(key: key, fill: true).frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            .clipShape(.rect(cornerRadius: 14))
            .overlay { RoundedRectangle(cornerRadius: 14).strokeBorder(.white, lineWidth: 1.5) }
            .contentShape(.rect(cornerRadius: 14))
    }

    private var swipe: some Gesture {
        DragGesture(minimumDistance: 16)
            .updating($drag) { value, offset, _ in
                let delta = value.translation
                if abs(delta.width) > abs(delta.height) && !reduceMotion {
                    offset = min(20, max(-20, delta.width * 0.45))
                }
            }
            .onEnded { value in
                let delta = value.translation
                if abs(delta.width) > max(26, abs(delta.height)) { turn(delta.width < 0 ? 1 : -1) }
            }
    }

    private var stack: some View {
        Color.clear.aspectRatio(1.22, contentMode: .fit).frame(maxWidth: 246)
            .overlay {
                GeometryReader { proxy in
                    let size = proxy.size
                    ZStack {
                        ForEach(photos.indices, id: \.self) { position in
                            let layer = (position + photos.count - index) % photos.count
                            if layer < 3 {
                                printView(position)
                                    .frame(width: size.width * 0.80, height: size.height * 0.85)
                                    .shadow(color: .black.opacity(0.13), radius: 3, y: 1)
                                    .rotationEffect(.degrees(layer == 1 ? -6 : layer == 2 ? 6 : Double(drag / 12)))
                                    .offset(x: layer == 0 ? drag : size.width * (layer == 1 ? -0.055 : 0.055),
                                            y: size.height * (layer == 0 ? 0.048 : -0.015))
                                    .zIndex(-Double(layer))
                            }
                        }
                    }
                    .frame(width: size.width, height: size.height)
                    .contentShape(.rect)
                    .onTapGesture { show(index) }
                    .simultaneousGesture(swipe)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel("查看照片")
                    .accessibilityValue("第 \(index + 1) 张，共 \(photos.count) 张")
                    .accessibilityAddTraits(.isButton)
                    .accessibilityAction { show(index) }
                    .accessibilityAdjustableAction { turn($0 == .increment ? 1 : -1) }
                }
            }
            .overlay(alignment: .bottom) {
                HStack(spacing: 0) {
                    PhotoStep(previous: true) { turn(-1) }
                    Text("\(index + 1) / \(photos.count)").monospacedDigit().onTapGesture { show(index) }
                    PhotoStep { turn(1) }
                }
                .labelStyle(.iconOnly).buttonStyle(.plain)
                .font(.caption.weight(.semibold)).foregroundStyle(.white)
                .background { Capsule().fill(.black.opacity(0.58)).padding(.vertical, 6) }
                .padding(.bottom, 9)
            }
    }

    var body: some View {
        Group {
            if photos.count == 2 {
                Color.clear.aspectRatio(2.04, contentMode: .fit).frame(maxWidth: 290)
                    .overlay {
                        HStack(spacing: 4) {
                            ForEach(photos.indices, id: \.self) { i in
                                Button { show(i) } label: { printView(i) }
                                    .buttonStyle(.plain).accessibilityLabel("打开图片 \(i + 1) / 2")
                            }
                        }
                    }
            } else { stack }
        }
        .fullScreenCover(isPresented: $requested, onDismiss: model.files.close) {
            MediaViewer(post: post, file: photos[index], fromPins: fromPins).withNotices()
        }
    }
}

struct MessageAttachment: View {
    @Environment(Model.self) private var model
    let post: Int64
    let file: Attachment
    let fromPins: Bool
    var thumbnailOnly = false
    var size: PhotoSize?
    var open: (URL) -> Void
    @State private var requested = false
    var body: some View {
        Button {
            if let target = file.target {
                model.files.open(target.id)
                requested = model.files.opening == target.id
            } else if let raw = file.url, let url = webLink(raw) { open(url) }
        } label: {
            if thumbnailOnly, let target = file.target {
                LocalPicture(key: target, box: size?.layout ?? CGSize(width: 204, height: 136))
            } else if let target = file.target {
                ZStack {
                    Color(uiColor: .tertiarySystemBackground)
                    Image(systemName: file.video ? "film" : "photo").foregroundStyle(.secondary)
                    LocalPicture(key: target)
                    if file.video {
                        Image(systemName: "play.fill").foregroundStyle(.white).padding(12)
                            .background(.black.opacity(0.55), in: .circle)
                    }
                }.frame(height: 156).clipShape(.rect(cornerRadius: 12))
            } else {
                Label(file.video ? "外部视频" : "外部图片", systemImage: "arrow.up.right.square")
                    .font(.subheadline).frame(minHeight: 38)
            }
        }.buttonStyle(.plain)
        .accessibilityLabel(file.video ? "打开视频" : "打开图片")
        .fullScreenCover(isPresented: $requested, onDismiss: model.files.close) {
            MediaViewer(post: post, file: file, fromPins: fromPins).withNotices()
        }
    }
}

struct DraftMedia: View {
    @Environment(Model.self) private var model
    var body: some View {
        HStack(spacing: 6) {
            ForEach(model.draft.attachments, id: \.self) { file in
                Button { model.files.remove(file) } label: {
                    ZStack {
                        Color.softIris
                        Image(systemName: file.video ? "film" : "photo")
                        if let key = file.target { LocalPicture(key: key, fill: true) }
                    }
                    .frame(width: 52, height: 46).clipShape(.rect(cornerRadius: 9))
                    .overlay(alignment: .topTrailing) {
                        Image(systemName: "xmark.circle.fill").symbolRenderingMode(.palette)
                            .foregroundStyle(.white, Color.black.opacity(0.65))
                    }
                }.accessibilityLabel("移除附件")
            }
            if model.files.uploading {
                ProgressView().controlSize(.small)
                Button("取消上传", systemImage: "xmark.circle") { model.files.cancel() }
                    .labelStyle(.iconOnly).frame(width: 42, height: 44)
            }
            Spacer()
        }
    }
}
