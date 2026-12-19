import SwiftUI
import UniformTypeIdentifiers

struct FileFolder: Decodable, Identifiable {
    let instance, name: String
    let channel: UInt32
    let count: Int
    let canUpload: Bool
    var id: String { instance }
}

struct SharedFile: Decodable, Identifiable {
    let id, bytes, createdAt: Int64
    let name, uploader: String
    let canDelete: Bool
}

struct FilePage: Decodable {
    let folders: [FileFolder]
    let current: FileFolder?
    let files: [SharedFile]
    let before: Int64?
}

struct FileUpdate: Decodable {
    let kind: String
    let request, channel: UInt32?
    let page: FilePage?
    let phase: String?
    let done, total: UInt64?
    let success, cancelled: Bool?
}

/// A picker grants read access only for the lifetime of one upload. Downloads
/// remain in a private temporary folder until the user chooses Save to Files.
@Observable final class ChannelFiles {
    struct Export: Identifiable { let url: URL; var id: URL { url } }
    @ObservationIgnored private unowned let model: Model
    private var sequence: UInt32 = 0
    private var reading: UInt32?
    private var working: UInt32?
    private var source: URL?
    private var output: URL?
    private var instance: String?
    private(set) var history = [Int64]()
    private(set) var page: FilePage?
    private(set) var label = ""
    private(set) var status = ""
    private(set) var progress = 0.0
    private(set) var cancellable = false
    var presented = false
    var export: Export?
    var busy: Bool { working != nil }
    var loading: Bool { reading != nil }
    var root: Bool { instance == nil }
    private let directory = URL.temporaryDirectory.appending(path: "RbleDownloads", directoryHint: .isDirectory)
    init(_ model: Model) {
        self.model = model
        try? FileManager.default.removeItem(at: directory)
    }

    func show(_ folder: String? = nil) {
        presented = true
        browse(folder)
    }

    func browse(_ folder: String?) {
        instance = folder
        history.removeAll()
        refresh()
    }

    func more() {
        guard let before = page?.before else { return }
        history.append(before)
        refresh()
    }

    func back() {
        guard !history.isEmpty else { return }
        history.removeLast()
        refresh()
    }

    private func send(_ payload: [String: Any]) -> UInt32? {
        sequence &+= 1
        return model.send("files", ["request": sequence, "action": payload]) ? sequence : nil
    }

    func refresh() {
        var action: [String: Any] = ["kind": "list"]
        action["instance"] = instance
        action["before"] = history.last
        page = nil
        reading = send(action)
    }

    func cancel() {
        guard let request = working, cancellable else { return }
        model.send("files", ["request": request, "action": ["kind": "cancel"]])
    }

    private func begin(_ action: [String: Any], name: String, canCancel: Bool = true) {
        guard let id = send(action) else { clearTemporary(); return }
        label = name
        progress = 0
        cancellable = canCancel
        status = canCancel ? "准备文件" : "正在移除"
        working = id
    }

    func upload(_ url: URL, in folder: String) {
        guard !busy, let dir = page?.current, dir.instance == folder, dir.canUpload, url.isFileURL else { return }
        if url.startAccessingSecurityScopedResource() { source = url }
        let name = url.lastPathComponent
        begin(["kind": "upload", "name": name, "instance": folder, "path": url.path], name: name)
    }

    func download(_ file: SharedFile) {
        guard !busy, let dir = page?.current, dir.instance == instance,
              page?.files.contains(where: { $0.id == file.id }) == true else { return }
        clearTemporary()
        let folder = directory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            let url = folder.appending(component: file.name, directoryHint: .notDirectory)
            output = url
            begin(["kind": "download", "instance": dir.instance, "id": file.id, "path": url.path], name: file.name)
        } catch { model.error("无法创建临时文件，请检查可用空间。") }
    }

    func remove(_ file: SharedFile) {
        guard !busy, file.canDelete, let key = page?.current?.instance else { return }
        begin(["kind": "remove", "instance": key, "id": file.id], name: file.name, canCancel: false)
    }

    func receive(_ value: FileUpdate) {
        switch value.kind {
        case "listed" where reading != nil && reading == value.request:
            reading = nil
            page = value.page
        case "changed" where presented && !busy && !loading:
            if root || value.channel == page?.current?.channel { refresh() }
        case "progress" where working != nil && working == value.request:
            let done = value.done ?? 0
            let total = value.total ?? 0
            progress = total > 0 ? min(1, Double(done) / Double(total)) : 0
            cancellable = value.phase != "confirming"
            status = switch value.phase {
            case "paused": "语音中，已暂停"
            case "transferring": "传输中 \(Int(progress * 100))%"
            case "confirming": "正在确认"
            default: "准备文件"
            }
        case "finished" where working != nil && working == value.request:
            working = nil
            if value.success == true {
                if let output {
                    export = Export(url: output)
                    if !presented {
                        model.failed = false
                        model.message = "文件已下载，打开服务器文件选择保存位置。"
                    }
                }
                else {
                    model.failed = false
                    model.message = cancellable || status == "正在确认" ? "已上传到频道文件。" : "文件已移除。"
                }
                if presented { history.removeAll(); refresh() }
            }
            if export == nil { clearTemporary() }
            status = ""
            label = ""
        default: break
        }
    }

    func clearTemporary() {
        source?.stopAccessingSecurityScopedResource()
        source = nil
        if let output { try? FileManager.default.removeItem(at: output.deletingLastPathComponent()) }
        output = nil
        export = nil
    }

    func reset() {
        presented = false
        cancel()
        working = nil
        reading = nil
        page = nil
        history.removeAll()
        status = ""
        label = ""
        clearTemporary()
    }
}

private struct ExportFile: UIViewControllerRepresentable {
    let url: URL
    func makeUIViewController(context: Context) -> UIDocumentPickerViewController {
        UIDocumentPickerViewController(forExporting: [url], asCopy: true)
    }
    func updateUIViewController(_ uiViewController: UIDocumentPickerViewController, context: Context) {}
}

struct FileBrowser: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var importFile = false
    @State private var uploadFolder = ""
    @State private var remove: SharedFile?

    private func fileRow(_ file: SharedFile, library: ChannelFiles) -> some View {
        HStack(spacing: 12) {
            Image(systemName: "doc").font(.title2).foregroundStyle(Color.iris)
            VStack(alignment: .leading, spacing: 4) {
                Text(file.name).lineLimit(2).truncationMode(.middle)
                Text("\(file.uploader) · \(ByteCountFormatter.string(fromByteCount: file.bytes, countStyle: .file))")
                    .font(.caption).foregroundStyle(.secondary)
                Text(Date(timeIntervalSince1970: TimeInterval(file.createdAt)), format: .dateTime.year().month().day().hour().minute())
                    .font(.caption2).foregroundStyle(.secondary)
            }
            Spacer()
            Button("下载", systemImage: "arrow.down.circle") { library.download(file) }
                .labelStyle(.iconOnly).font(.title2).frame(minWidth: 44, minHeight: 44)
                .buttonStyle(.borderless).disabled(library.busy)
        }.swipeActions(allowsFullSwipe: false) {
            if file.canDelete {
                Button("移除", systemImage: "trash", role: .destructive) { remove = file }.disabled(library.busy)
            }
        }
    }

    @ViewBuilder private func contents(_ page: FilePage, library: ChannelFiles) -> some View {
        if page.current != nil {
            if page.files.isEmpty { ContentUnavailableView("还没有文件", systemImage: "folder") }
            ForEach(page.files) { file in fileRow(file, library: library) }
            if !library.history.isEmpty || page.before != nil {
                HStack {
                    Button("上一页") { library.back() }.disabled(library.history.isEmpty)
                    Spacer()
                    Button("下一页") { library.more() }.disabled(page.before == nil)
                }.buttonStyle(.borderless)
            }
        } else {
            if page.folders.isEmpty { ContentUnavailableView("暂无可见目录", systemImage: "folder") }
            ForEach(page.folders) { folder in
                Button { library.browse(folder.instance) } label: {
                    HStack {
                        Label(folder.name, systemImage: "folder")
                        Spacer()
                        Text("\(folder.count)").foregroundStyle(.secondary)
                        Image(systemName: "chevron.right").font(.caption).foregroundStyle(.tertiary)
                    }.frame(minHeight: 36)
                }
            }
        }
    }

    private func fileList(_ library: ChannelFiles) -> some View {
        List {
            if library.busy {
                Section {
                    VStack(alignment: .leading, spacing: 10) {
                        Text(library.label).lineLimit(1).truncationMode(.middle)
                        ProgressView(value: library.progress)
                        HStack {
                            Text(library.status).font(.subheadline).foregroundStyle(.secondary)
                            Spacer()
                            if library.cancellable { Button("取消传输") { library.cancel() }.buttonStyle(.borderless) }
                        }
                    }.padding(.vertical, 5)
                }
            }
            if library.loading {
                ProgressView().frame(maxWidth: .infinity)
            } else if let page = library.page {
                contents(page, library: library)
            } else {
                Button("重新加载") { library.refresh() }
            }
        }
    }

    var body: some View {
        @Bindable var library = model.library
        NavigationStack {
            fileList(library)
            .refreshable { library.refresh() }
            .navigationTitle(library.page?.current?.name ?? "服务器文件")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    if !library.root { Button("所有频道", systemImage: "chevron.left") { library.browse(nil) } }
                }
                ToolbarItemGroup(placement: .topBarTrailing) {
                    if let dir = library.page?.current, dir.canUpload {
                        Button("上传文件", systemImage: "arrow.up.doc") {
                            uploadFolder = dir.instance
                            importFile = true
                        }.disabled(library.busy)
                    }
                    Button("完成") { dismiss() }
                }
            }
            .fileImporter(isPresented: $importFile, allowedContentTypes: [.data]) { result in
                switch result {
                case .success(let url): library.upload(url, in: uploadFolder)
                case .failure: model.error("无法读取所选文件。")
                }
            }
            .sheet(item: $library.export, onDismiss: { library.clearTemporary() }) { item in ExportFile(url: item.url) }
            .confirmationDialog("从频道移除这个文件？", isPresented: Binding(get: { remove != nil }, set: { if !$0 { remove = nil } }), presenting: remove) { file in
                Button("移除", role: .destructive) { library.remove(file) }
            } message: { file in Text(file.name) }
        }.withNotices()
    }
}
