import SwiftUI

struct MemberChoice: Decodable, Identifiable {
    let portrait: Portrait?
    let member: Int64?
    let kind, name, token: String
    var id: String { token }
    var caption: String {
        if let member { return "#\(member)" }
        return kind == "role" ? "角色" : "全员"
    }
}

@Observable final class RecipientPicker {
    @ObservationIgnored private unowned let model: Model
    @ObservationIgnored private var sequence: UInt32 = 0
    private(set) var items: [MemberChoice] = []
    private(set) var fetching = false
    private(set) var pending: UInt32?

    init(_ model: Model) { self.model = model }
    func clear() {
        sequence &+= 1
        items = []
        fetching = false
        pending = nil
    }
    func search(_ query: String, inChannel: Bool) {
        clear()
        var body: [String: Any] = ["request": sequence, "query": String(query.prefix(64))]
        if inChannel {
            guard let place = model.selected, !place.direct else { return }
            body["instance"] = place.instance
        }
        fetching = model.send("targets", body)
    }
    func receive(_ id: UInt32, items: [MemberChoice]) {
        guard id == sequence else { return }
        fetching = false
        self.items = items
    }
    func start(_ member: Int64) {
        guard pending == nil, member > 0, let me = model.account?.id, member != me else { return }
        if let place = model.places?.first(where: { $0.direct && $0.peerId == member && $0.canBrowse }) {
            model.callSheet = false
            model.browse(place)
            return
        }
        sequence &+= 1
        if model.send("direct", ["request": sequence, "member": member]) { pending = sequence }
    }
    func opened(_ id: UInt32, destination: Destination?) {
        guard id == pending else { return }
        pending = nil
        guard let destination, let place = model.places?.first(where: { $0.instance == destination.instance && $0.direct })
            else { return }
        model.callSheet = false
        model.browse(place)
    }
}

struct NewConversation: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State var query = ""
    @State private var selected: MemberChoice?

    var body: some View {
        let picker = model.recipients
        NavigationStack {
            List(picker.items) { item in
                if item.member != nil {
                    Button { selected = item } label: {
                        HStack(spacing: 12) {
                            Avatar(name: item.name, size: 40, asset: item.portrait?.avatarAssetId, equipment: item.portrait?.equipment)
                            Glyphs.label(item.name).font(.body).lineLimit(1)
                            Spacer()
                            Text(item.caption).font(.caption).foregroundStyle(.secondary)
                        }
                    }.buttonStyle(.plain).disabled(picker.pending != nil)
                }
            }
            .overlay {
                if picker.fetching || picker.pending != nil { ProgressView() }
                else if picker.items.isEmpty { ContentUnavailableView("没有匹配的成员", systemImage: "person.crop.circle") }
            }
            .sheet(item: $selected) { item in if let id = item.member { MemberCardSheet(id: id) } }
            .navigationTitle("查找成员").navigationBarTitleDisplayMode(.inline)
            .searchable(text: $query, prompt: "成员昵称或编号")
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("取消") { dismiss() } } }
            .onChange(of: query, initial: true) { _, value in picker.search(value, inChannel: false) }
            .onChange(of: model.path) { _, path in if !path.isEmpty { dismiss() } }
            .onDisappear { picker.clear() }
        }
    }
}

extension Draft {
    // A zero-width terminator is only part of the local editor. Typed names
    // stay literal. Only an explicit choice can add a stable mention.
    static let end = "\u{2063}"
    mutating func bind(_ name: String, to token: String) -> String {
        if let current = mentions.first(where: { $0.value == token }) { return current.key }
        let label = "@" + name.replacingOccurrences(of: Self.end, with: "")
        var alias = label + Self.end
        var n = 2
        while mentions[alias] != nil {
            alias = label + "·\(n)" + Self.end
            n += 1
        }
        mentions[alias] = token
        return alias
    }
    mutating func cancelQuote() {
        if let prefix = replyPrefix, text.hasPrefix(prefix) { text.removeFirst(prefix.count) }
        replyPrefix = nil
        replyingTo = nil
        reference = ""
    }

    mutating func quote(_ post: Post, mention: Bool) {
        cancelQuote()
        replyingTo = post.id
        reference = post.summary
        guard mention else { return }
        let token = "@{member:\(post.author)}"
        guard !wire.contains(token) else { return }
        let prefix = bind(post.nickname, to: token) + " "
        text = prefix + text
        replyPrefix = prefix
    }

    var wire: String {
        var result = text
        for (label, token) in mentions.sorted(by: { $0.key.count > $1.key.count }) {
            result = result.replacingOccurrences(of: label, with: token)
        }
        return result.replacingOccurrences(of: Self.end, with: "")
    }
    mutating func restore(_ content: Post.Content) {
        for run in content.runs {
            guard let token = run.mention?.token else { continue }
            let alias = bind(String(run.text.dropFirst()), to: token)
            text = text.replacingOccurrences(of: token, with: alias)
        }
    }
}
