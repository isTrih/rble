import SwiftUI

struct ForumList: View {
    @Environment(Model.self) private var model
    let page: Timeline
    var showNew = true
    var selected: (() -> Void)?
    @State private var creating = false

    var body: some View {
        List {
            if page.topics.isEmpty {
                ContentUnavailableView("还没有帖子", systemImage: "text.bubble")
                    .listRowBackground(Color.clear)
            }
            ForEach(page.topics) { topic in
                Button {
                    guard let place = model.selected else { return }
                    selected?()
                    model.browse(place, topic: topic.id)
                } label: {
                    VStack(alignment: .leading, spacing: 8) {
                        HStack {
                            if model.hasDraft(in: page.channel.instance, topic: topic.id) {
                                Text("草稿").font(.caption.weight(.semibold)).foregroundStyle(Color.iris).fixedSize()
                            }
                            if topic.pinned { Image(systemName: "pin.fill").foregroundStyle(Color.iris) }
                            if topic.locked { Image(systemName: "lock.fill").foregroundStyle(.secondary) }
                            if topic.archived { Image(systemName: "archivebox").foregroundStyle(.secondary) }
                            Glyphs.label(topic.title).lineLimit(2).font(.headline)
                        }
                        if !topic.tags.isEmpty {
                            Text(topic.tags.map { "#\($0)" }.joined(separator: "  ")).lineLimit(1)
                                .foregroundStyle(Color.iris).font(.footnote.weight(.medium))
                        }
                        Glyphs.label(topic.summary).font(.subheadline).lineLimit(3).foregroundStyle(.secondary)
                        HStack {
                            Text(topic.nickname).lineLimit(1)
                            Text(Date(timeIntervalSince1970: TimeInterval(topic.lastActive)), style: .relative)
                            Spacer()
                            Label("\(topic.replies)", systemImage: "bubble.left")
                        }.font(.caption).foregroundStyle(.secondary)
                    }.contentShape(.rect).padding(.vertical, 5)
                }.buttonStyle(.plain)
                .contextMenu { TopicActions(topic: topic, access: page.access) }
            }
            if page.moreTopics != nil {
                Button("更多讨论") { _ = model.messageAction(["kind": "more_topics"]) }
            }
        }
        .refreshable { _ = model.messageAction(["kind": "reload"]) }
        .safeAreaInset(edge: .bottom) {
            if showNew && page.access.createTopic {
                Button("发布帖子", systemImage: "square.and.pencil") { creating = true }
                    .rbleButtonStyle(prominent: true).controlSize(.large).padding(.vertical, 8)
            }
        }
        .sheet(isPresented: $creating) { NewPost().withNotices() }
        .task(id: showNew && !model.protected ? page.topics.map(\.id).max() : nil) {
            guard showNew, !model.protected, let id = page.topics.map(\.id).max() else { return }
            _ = model.messageAction(["kind": "seen", "id": id])
        }
    }
}

private struct NewPost: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var submitted: UUID?
    var body: some View {
        @Bindable var state = model
        NavigationStack {
            Form {
                Section {
                    TextField("帖子标题", text: $state.draft.title).font(.headline)
                    TextField("标签，用空格分隔", text: $state.draft.tags)
                    MessageEditor(post: true)
                }
                if model.timeline?.access.upload == true && model.files.enabled {
                    Section {
                        MediaPicker(avatar: false).disabled(!model.files.allowFile)
                        if model.files.uploading || !model.draft.attachments.isEmpty { DraftMedia() }
                    }
                }
            }
            .navigationTitle("发布帖子").navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("取消") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("发布") { submitted = model.draft.id; model.submit() }
                        .disabled(model.draft.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ||
                                  !model.draft.valid || model.files.uploading)
                }
            }
            .onChange(of: model.draft.id) { old, _ in if submitted == old { dismiss() } }
        }
    }
}

struct TopicHeader: View {
    let topic: Topic
    let access: Timeline.Access
    var body: some View {
        HStack {
            VStack(alignment: .leading, spacing: 4) {
                Glyphs.label(topic.title).font(.headline).lineLimit(2)
                Text("\(topic.replies) 条回复  " + topic.tags.map { "#\($0)" }.joined(separator: "  "))
                    .lineLimit(1).font(.footnote).foregroundStyle(.secondary)
            }
            Spacer()
            if access.pin || access.moderate {
                Menu("管理讨论", systemImage: "ellipsis.circle") { TopicActions(topic: topic, access: access) }
                    .labelStyle(.iconOnly).frame(width: 44, height: 44)
            }
        }.padding(.horizontal).padding(.vertical, 9).background(Color.softIris)
    }
}

private struct TopicActions: View {
    @Environment(Model.self) private var model
    let topic: Topic
    let access: Timeline.Access
    private func toggle(_ key: String, _ value: Bool) {
        _ = model.messageAction(["kind": "topic_settings", "id": topic.id, "settings": [key: !value]])
    }
    var body: some View {
        if access.pin {
            Button(topic.pinned ? "取消置顶" : "置顶", systemImage: "pin") { toggle("pinned", topic.pinned) }
        }
        if access.moderate {
            Button(topic.locked ? "解锁" : "锁定", systemImage: "lock") { toggle("locked", topic.locked) }
            Button(topic.archived ? "恢复讨论" : "归档", systemImage: "archivebox") { toggle("archived", topic.archived) }
        }
    }
}
