import SwiftUI

// Only the local core constructs a destination. The public lobby cannot
// supply a URL, actions, rich text, or a community identity.
nonisolated struct TableRoom: Decodable, Equatable, Sendable {
    enum Phase: String, Decodable { case waiting, playing, full, missing, offline }
    let code, game, host, seats: String
    let state: Phase
    let target: URL
    var watch: Bool { state == .playing || state == .full }
    var title: String {
        switch state {
        case .waiting: "等人中"
        case .playing: "进行中"
        case .full: "已满员"
        case .missing: "已结束或未公开"
        case .offline: "暂时无法连接"
        }
    }
    var action: String { watch ? "观战" : state == .waiting ? "加入房间" : "打开原链接" }
}

struct TableCard: View {
    @Environment(\.scenePhase) private var scene
    @State private var visible = false
    let code: String
    #if os(watchOS)
    @Environment(\.openURL) private var openURL
    @Environment(WatchStore.self) private var store
    @State private var table: TableRoom?
    let invitation: String
    #else
    @Environment(Model.self) private var model
    @State private var copied = false
    let open: (URL) -> Void
    let copy: (String) -> Void
    private var table: TableRoom? { model.tableRooms[code] }
    #endif
    private var active: Bool { visible && scene == .active }
    private var accent: Color {
        if table?.watch == true { return Color(red: 0.35, green: 0.28, blue: 0.73) }
        if table?.state == .waiting { return Color(red: 0.03, green: 0.46, blue: 0.41) }
        return Color(red: 0.33, green: 0.38, blue: 0.46)
    }
    private var subtitle: String {
        guard let table else { return "正在查询" }
        if table.seats.isEmpty { return table.title }
        return "房主  " + (table.host.isEmpty ? "未提供" : table.host)
    }

    private var action: some View {
        Button {
            guard let table else { return }
            #if os(watchOS)
            openURL(table.target)
            #else
            open(table.target)
            #endif
        } label: {
            HStack(spacing: 5) {
                Image(systemName: table?.watch == true ? "eye" : "arrow.up.right")
                Text(table?.action ?? "查询中")
            }
            .font(.subheadline.weight(.semibold)).lineLimit(1).minimumScaleFactor(0.78)
            .padding(.horizontal, 12).frame(minHeight: 41)
            .foregroundStyle(.white).background(accent, in: .rect(cornerRadius: 11))
        }.buttonStyle(.plain).disabled(table == nil)
    }

    var body: some View {
        Group {
            #if os(watchOS)
            VStack(alignment: .leading, spacing: 3) {
                Label(code, systemImage: "die.face.5.fill").font(.caption2.bold()).foregroundStyle(.mint)
                Text(verbatim: table?.game ?? "桌游邀请").font(.headline).lineLimit(1)
                Text(verbatim: subtitle).font(.caption2).lineLimit(1)
                if let table, !table.seats.isEmpty {
                    Text("\(table.seats) · \(table.title)").font(.caption2).foregroundStyle(.secondary)
                }
                action
            }
            #else
            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    Text("DEND 桌游厅").font(.caption.weight(.semibold))
                    Spacer(minLength: 4)
                    Button {
                        copy(code)
                        copied = true
                    } label: {
                        HStack(spacing: 5) {
                            Text(verbatim: code).monospacedDigit()
                            Image(systemName: copied ? "checkmark" : "doc.on.doc")
                        }.font(.caption.bold()).padding(.horizontal, 9).padding(.vertical, 6)
                            .background(.white.opacity(0.85), in: .rect(cornerRadius: 8))
                            .frame(minHeight: 36).contentShape(.rect)
                    }.buttonStyle(.plain)
                        .accessibilityLabel(copied ? "已复制房号" : "复制房号 \(code)")
                        .task(id: copied) {
                            guard copied else { return }
                            try? await Task.sleep(for: .seconds(1.5))
                            if !Task.isCancelled { copied = false }
                        }
                }.foregroundStyle(accent)
                HStack(spacing: 11) {
                    Image(systemName: "die.face.5.fill").font(.system(size: 39))
                        .rotationEffect(.degrees(-9)).foregroundStyle(accent).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 4) {
                        Text(verbatim: table?.game ?? "桌游邀请").font(.headline)
                        Glyphs.label(subtitle).font(.subheadline).foregroundStyle(.secondary)
                    }.lineLimit(1)
                }
                HStack(spacing: 6) {
                    if let table, !table.seats.isEmpty {
                        ViewThatFits(in: .horizontal) {
                            Label("\(table.seats) · \(table.title)", systemImage: "person.2")
                            Text(verbatim: table.seats)
                        }.font(.footnote.weight(.medium)).foregroundStyle(accent).lineLimit(1)
                        Spacer(minLength: 2)
                    }
                    action
                }.padding(.top, 5)
            }
            .padding(.horizontal, 14).padding(.top, 4).padding(.bottom, 12)
            .frame(maxWidth: 326, alignment: .leading).foregroundStyle(.primary)
            .background { LinearGradient(colors: [accent.opacity(0.12), accent.opacity(0.035), accent.opacity(0.10)],
                                       startPoint: .topLeading, endPoint: .bottomTrailing)
                .background(.white).clipShape(.rect(cornerRadius: 16)) }
            .overlay { RoundedRectangle(cornerRadius: 16).strokeBorder(accent.opacity(0.16)) }
            #endif
        }
        .onScrollVisibilityChange(threshold: 0.05) { visible = $0 }
        .task(id: active ? code : nil) {
            guard active else { return }
            try? await Task.sleep(for: .milliseconds(140))
            while !Task.isCancelled {
                #if os(watchOS)
                let result = await store.lobby.preview(invitation)
                guard !Task.isCancelled else { return }
                table = result
                #else
                guard model.account != nil else { return }
                model.send("table_preview", ["code": code])
                #endif
                try? await Task.sleep(for: .seconds(table?.state == .missing ? 60 : 12))
            }
        }
    }
}
