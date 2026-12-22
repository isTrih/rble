import SwiftUI

struct ChannelAdmin: View {
    @Environment(Model.self) private var model
    @State private var creating = false
    @State private var newName = ""
    @State private var forum = false
    @State private var retiring: Listing?
    @State private var arrange = false
    var body: some View {
        List {
            if model.account?.canManageChannels == true, let directory = model.directory {
                Section {
                    Button("排序与默认频道", systemImage: "arrow.up.arrow.down") { arrange = true }
                    Button("创建语音频道", systemImage: "waveform.badge.plus") { forum = false; newName = ""; creating = true }
                    Button("创建文字论坛", systemImage: "text.bubble") { forum = true; newName = ""; creating = true }
                }
                Section("频道") {
                    ForEach(directory.channels) { channel in
                        NavigationLink {
                            ChannelEditor(listing: channel)
                        } label: {
                            HStack {
                                ChannelMark(id: channel.iconUploadId, emoji: channel.avatar, size: 30)
                                Text(channel.label)
                                Spacer()
                                if channel.instance == directory.layout.defaultChannel {
                                    Text("默认").font(.caption).foregroundStyle(Color.iris)
                                }
                                if channel.mode == "forum" { Image(systemName: "text.bubble") }
                                if channel.mode == "voice_only" { Image(systemName: "speaker.wave.2") }
                            }
                        }.swipeActions {
                            if channel.id != 0 && channel.instance != directory.layout.defaultChannel {
                                Button("归档", systemImage: "archivebox", role: .destructive) { retiring = channel }
                            }
                        }
                    }
                }
            } else { ProgressView() }
        }
        .navigationTitle("频道管理").navigationBarTitleDisplayMode(.inline)
        .task { model.send("admin_directory") }
        .refreshable { model.send("admin_directory") }
        .navigationDestination(isPresented: $arrange) {
            if let directory = model.directory {
                LayoutEditor(channels: directory.channels, layout: directory.layout)
            }
        }
        .alert(forum ? "创建文字论坛" : "创建语音频道", isPresented: $creating) {
            TextField("频道名称", text: $newName)
            Button("取消", role: .cancel) {}
            Button("创建") { model.send(forum ? "create_forum" : "create_channel", ["name": newName]) }
                .disabled(newName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        }
        .confirmationDialog("归档频道？", isPresented: Binding(
            get: { retiring != nil }, set: { if !$0 { retiring = nil } }
        ), titleVisibility: .visible, presenting: retiring) { channel in
            Button("归档 \(channel.label)", role: .destructive) {
                model.send("archive_channel", ["instance": channel.instance])
            }
        } message: { _ in Text("归档后将从频道列表移除，语音频道需为空。") }
    }
}

private struct ChannelEditor: View {
    @Environment(Model.self) private var model
    let listing: Listing
    @State private var draft = ChannelProfile(revision: -1, nickname: "", avatar: "",
                                               announcement: "", description: "", mode: "mixed")
    var body: some View {
        Form {
            if model.channel?.instance == listing.instance && draft.revision >= 0 {
                Section("基本信息") {
                    TextField("频道昵称", text: $draft.nickname)
                    let icon = draft.iconUploadId ?? model.channel?.iconUploadId
                    HStack(spacing: 16) {
                        ChannelMark(id: icon, emoji: draft.avatar, size: 54)
                        if model.files.changingAvatar {
                            ProgressView()
                            Button("取消上传") { model.files.cancel() }
                        } else if model.files.enabled {
                            MediaPicker(avatar: true, instance: listing.instance, receive: { draft.iconUploadId = $0 })
                        }
                    }
                    if (icon ?? 0) > 0 {
                        Button("恢复频道图标") { draft.iconUploadId = 0 }.disabled(model.files.busy)
                    }
                    TextField("备用图标 · 一个表情", text: $draft.avatar)
                    if listing.mode != "forum" { Toggle("纯语音", isOn: $draft.voiceOnly) }
                }
                Section("公告") { TextField("频道公告", text: $draft.announcement, axis: .vertical).lineLimit(2...8) }
                Section("介绍") { TextField("频道介绍", text: $draft.description, axis: .vertical).lineLimit(3...10) }
            } else { ProgressView() }
        }
        .navigationTitle(listing.label).navigationBarTitleDisplayMode(.inline)
        .toolbar {
            Button("保存") {
                do {
                    model.send("configure_channel", ["instance": listing.instance, "profile": try model.object(draft)])
                } catch { model.error("无法保存频道。") }
            }.disabled(model.files.changingAvatar || draft.revision < 0 || draft.avatar.count > 1 || model.channel?.instance != listing.instance)
        }
        .task {
            model.channel = nil
            model.send("channel_profile", ["instance": listing.instance])
        }
        .onChange(of: model.channel?.profile.revision) { _, _ in
            if let channel = model.channel, channel.instance == listing.instance { draft = channel.profile }
        }
    }
}

private struct LayoutEditor: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    let channels: [Listing]
    @State var layout: ChannelLayout
    @State private var name = ""
    @State private var adding = false

    var body: some View {
        List {
            Picker("默认频道", selection: $layout.defaultChannel) {
                Text("跟随语音服务器").tag(String?.none)
                ForEach(channels.filter { $0.mode != "forum" }) { channel in Text(channel.label).tag(Optional(channel.instance)) }
            }
            Section("分类排序") {
                ForEach(layout.sections.indices, id: \.self) { index in
                    TextField("分类名称", text: $layout.sections[index].title)
                }
                .onMove { layout.sections.move(fromOffsets: $0, toOffset: $1) }
                .onDelete { layout.sections.remove(atOffsets: $0) }
                Button("新建分类", systemImage: "plus") { adding = true }
                    .disabled(layout.sections.count >= 64)
            }
            ForEach(layout.sections.indices, id: \.self) { index in
                let group = layout.sections[index]
                Section(group.title) {
                    ForEach(group.channels, id: \.self) { key in
                        if let channel = channels.first(where: { $0.instance == key }) {
                            row(channel, section: index)
                        }
                    }
                    .onMove { layout.sections[index].channels.move(fromOffsets: $0, toOffset: $1) }
                }
            }
            let used = Set(layout.sections.flatMap(\.channels))
            Section("未分类") {
                ForEach(channels.filter { !used.contains($0.instance) }) { channel in row(channel, section: nil) }
            }
        }
        .navigationTitle("频道排版").navigationBarTitleDisplayMode(.inline)
        .toolbar {
            EditButton()
            Button("保存") {
                do {
                    if model.send("layout", ["layout": try model.object(layout)]) { dismiss() }
                } catch { model.error("无法保存排版。") }
            }.disabled(layout.sections.contains { $0.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty })
        }
        .alert("新建分类", isPresented: $adding) {
            TextField("分类名称", text: $name)
            Button("取消", role: .cancel) {}
            Button("添加") {
                layout.sections.append(.init(title: name, channels: []))
                name = ""
            }.disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        }
    }

    private func row(_ channel: Listing, section: Int?) -> some View {
        Menu {
            ForEach(layout.sections.indices, id: \.self) { i in
                Button(layout.sections[i].title) { move(channel.instance, to: i) }.disabled(section == i)
            }
            if section != nil { Button("移出分类") { move(channel.instance, to: nil) } }
        } label: {
            HStack { Text(channel.label); Spacer(); Image(systemName: "folder") }
        }.disabled(layout.sections.isEmpty)
    }

    private func move(_ instance: String, to target: Int?) {
        for i in layout.sections.indices { layout.sections[i].channels.removeAll { $0 == instance } }
        if let target { layout.sections[target].channels.append(instance) }
    }
}
