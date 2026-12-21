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

    @concurrent func prepare() async throws -> ClipEncoder.Prepared {
        try Task.checkCancellation()
        if !movie {
            let opts: [CFString: Any] = [kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceThumbnailMaxPixelSize: 2560, kCGImageSourceCreateThumbnailWithTransform: true]
            guard let src = CGImageSourceCreateWithURL(source as CFURL, nil),
                  let image = CGImageSourceCreateThumbnailAtIndex(src, 0, opts as CFDictionary) else {
                throw CocoaError(.fileReadCorruptFile)
            }
            let output = directory.appending(path: "photo.png")
            try Task.checkCancellation()
            try ClipEncoder.write(image, to: output)
            return ClipEncoder.Prepared(path: output.path)
        }
        return try await ClipEncoder.prepare(source, in: directory)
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
    @ObservationIgnored private var imported: ((ImportedCosmetic) -> Void)?
    private(set) var importingArt = false
    var busy: Bool { uploading || changingAvatar || importingArt }
    @ObservationIgnored private var item: PickedMedia?
    @ObservationIgnored private var preparation: Task<Void, Never>?
    @ObservationIgnored private var request: String?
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
            if importingArt, model.account?.has(5) == true, event.success == true, let art = event.cosmetic {
                imported?(art)
            }
            if uploading, event.success == true, let attachment = event.attachment {
                append(attachment)
            }
            finish()
        case "decoration":
            guard let key = event.key else { return }
            ornaments.removeValue(forKey: key)?.forEach { $0.resume(returning: event.artwork) }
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
    func decoration(_ key: DecorationKey) async -> Decoration? {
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
        request = nil
        changingAvatar = false
        uploading = false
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
                if !Task.isCancelled { model.error("请选择 32 MiB 以内的 PNG、JPEG 或 WebP。") }
                finish()
            }
        }
    }
    func clearAvatar() {
        guard canAvatar, !busy else { return }
        let id = UUID().uuidString
        if action(["kind": "avatar", "request": id]) {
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

    func pick(avatar: Bool, load: @escaping @MainActor () async throws -> PickedMedia?) {
        guard enabled, !busy, avatar ? canAvatar : allowFile else { return }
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
                let result = try await file.prepare()
                guard request == id, !Task.isCancelled else { return }
                var command: [String: Any] = ["kind": avatar ? "avatar" : "attach", "request": id, "path": result.path]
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
    @State private var showing = false
    @State private var selection: PhotosPickerItem?
    @State private var draft: UUID?
    @State private var user: Int64?
    var body: some View {
        Button(avatar ? "更换头像" : "照片或视频", systemImage: avatar ? "person.crop.circle" : "photo.on.rectangle") {
            draft = model.draft.id
            user = model.account?.id
            showing = true
        }
        .disabled(model.files.busy || (!avatar && !model.files.allowFile))
        .photosPicker(isPresented: $showing, selection: $selection, matching: avatar ? .images : .any(of: [.images, .videos]),
                      preferredItemEncoding: .current)
        .onChange(of: selection) { _, chosen in
            guard let chosen else { return }
            selection = nil
            guard user == model.account?.id, avatar || draft == model.draft.id else { return }
            model.files.pick(avatar: avatar) { try await chosen.loadTransferable(type: PickedMedia.self) }
        }
    }
}

// Only visible rows own decoded surfaces. Rust authenticates even cache hits.
struct LocalPicture: View {
    @Environment(Model.self) private var model
    let key: PictureKey
    var fill = false
    var thumbnailOnly = false
    @State private var image: UIImage?
    var body: some View {
        Group {
            if let image, thumbnailOnly {
                let size = image.size
                let width = min(size.width, 300, 272 * size.width / max(1, size.height))
                Image(uiImage: image).resizable().scaledToFit()
                    .frame(maxWidth: width)
                    .clipShape(.rect(cornerRadius: 12))
            } else if let image {
                Image(uiImage: image).resizable().aspectRatio(contentMode: fill ? .fill : .fit)
            } else if thumbnailOnly {
                RoundedRectangle(cornerRadius: 12).fill(.quaternary)
                    .frame(width: 150, height: 104).overlay { Image(systemName: "photo").foregroundStyle(.secondary) }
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

struct MessageAttachment: View {
    @Environment(Model.self) private var model
    let file: Attachment
    var thumbnailOnly = false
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
                LocalPicture(key: target, thumbnailOnly: true)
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
        .fullScreenCover(isPresented: $requested, onDismiss: {
            if model.files.opening == file.uploadId { model.files.close() }
        }) {
            MediaViewer(file: file).withNotices()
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
