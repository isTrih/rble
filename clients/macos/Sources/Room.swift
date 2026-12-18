import SwiftUI

struct RoomPanel: View {
    let model: Model

    var body: some View {
        if let room = model.room {
            VStack(alignment: .leading, spacing: 20) {
                HStack(spacing: 12) {
                    VStack(alignment: .leading, spacing: 7) {
                        EmojiText(room.name, size: 28).font(.title.bold()).lineLimit(1)
                        Text("\(room.participants.count) 位成员").foregroundStyle(.secondary)
                    }
                    Spacer()
                    Label(room.udp ? "加密 UDP" : "TLS 隧道", systemImage: "lock.shield.fill")
                        .foregroundStyle(Color.leaf).font(.callout.weight(.medium))
                        .padding(.horizontal, 12).padding(.vertical, 7)
                        .background(Color.leaf.opacity(0.1), in: .capsule)
                }
                ScrollView {
                    LazyVStack(spacing: 10) {
                        ForEach(room.participants) { member in
                            MemberRow(model: model, member: member, mine: member.id == room.session)
                        }
                    }.padding(.vertical, 2)
                }
                Text("IP地址位置数据由纯真CZ88提供支持").font(.caption).foregroundStyle(.secondary)
            }
        } else {
            VStack(spacing: 13) {
                Spacer()
                Bird().frame(width: 180)
                Text(model.phase == "offline" ? "准备好说话了吗？" : model.status).font(.title2.bold())
                Text(model.phase == "offline" ? "加入后默认静音，随时可以开启麦克风。" : "正在连接 \(model.host)")
                    .foregroundStyle(.secondary)
                if model.phase == "offline" {
                    Button { model.join() } label: { Label("加入语音", systemImage: "headphones").padding(.horizontal, 14) }
                        .buttonStyle(.borderedProminent).controlSize(.large).padding(.top, 7)
                } else {
                    Button("取消") { model.leave() }.controlSize(.large)
                }
                Spacer()
            }.frame(maxWidth: .infinity)
        }
    }
}

private struct MemberRow: View {
    let model: Model
    let member: Peer
    let mine: Bool
    var speaking: Bool { model.talking.contains(member.id) }
    var body: some View {
        HStack(spacing: 14) {
            Avatar(name: member.display, size: 42, speaking: speaking)
            VStack(alignment: .leading, spacing: 5) {
                HStack(spacing: 7) {
                    EmojiText(member.display).font(.headline).lineLimit(1)
                    if mine { Text("我").font(.caption.bold()).foregroundStyle(Color.iris) }
                    if let level = member.level { Text("Lv.\(level)").font(.caption.monospacedDigit()).foregroundStyle(.secondary) }
                }
                HStack(spacing: 12) {
                    Text("@\(member.username)").lineLimit(1)
                    if !member.region.isEmpty {
                        EmojiText("\(member.flag) \(member.region)", size: 15).lineLimit(1)
                    }
                }.foregroundStyle(.secondary).font(.callout)
            }
            Spacer(minLength: 5)
            if member.deafened || member.selfDeafened {
                Image(systemName: "speaker.slash.fill").foregroundStyle(.secondary).help("已关闭听筒")
            } else if member.muted || member.selfMuted || member.suppressed {
                Image(systemName: "mic.slash.fill").foregroundStyle(.secondary).help("已静音")
            } else if speaking {
                Label("说话中", systemImage: "waveform").foregroundStyle(Color.leaf)
            } else { Image(systemName: "mic").foregroundStyle(.secondary).help("麦克风已开启") }
            if let id = member.userId, mine || model.account?.canReadConnections == true {
                Button { model.navigate(.history, userId: id) } label: {
                    Image(systemName: "clock.arrow.circlepath")
                }.buttonStyle(.plain).foregroundStyle(.secondary).help("查看连接记录")
            }
        }.padding(.horizontal, 18).padding(.vertical, 14)
        .background(speaking ? Color.leaf.opacity(0.10) : Color.primary.opacity(0.035), in: .rect(cornerRadius: 15))
    }
}

struct VoiceBar: View {
    let model: Model
    private func tool(_ symbol: String, _ title: String, active: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol).font(.system(size: 16, weight: .medium)).frame(width: 27, height: 27)
                .foregroundStyle(active ? Color.iris : .secondary)
        }.buttonStyle(.glass).buttonBorderShape(.circle).help(title).accessibilityLabel(title)
    }
    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: "waveform").font(.title2).foregroundStyle(Color.leaf)
            VStack(alignment: .leading, spacing: 2) {
                Text(model.status).font(.system(size: 13, weight: .semibold))
                if let room = model.room {
                    EmojiText(room.name, size: 14).foregroundStyle(.secondary).lineLimit(1).font(.caption)
                }
            }
            Spacer(minLength: 5)
            if model.ptt && !model.muted && !model.deaf {
                Text(model.pressing ? "正在说话" : "按住说话").fontWeight(.medium)
                    .foregroundStyle(model.pressing ? .white : Color.iris)
                    .padding(.horizontal, 15).frame(height: 34)
                    .background(model.pressing ? Color.iris : Color.iris.opacity(0.12), in: .capsule)
                    .contentShape(.capsule)
                    .gesture(DragGesture(minimumDistance: 0).onChanged { _ in model.press() }.onEnded { _ in model.release() })
                    .onDisappear { model.release() }.help("按住此处或空格键说话")
            }
            tool(model.muted || model.deaf ? "mic.slash.fill" : "mic.fill",
                 model.muted || model.deaf ? "开启麦克风" : "静音", active: !model.muted && !model.deaf) {
                model.setMuted(!model.muted && !model.deaf)
            }
            tool(model.deaf ? "speaker.slash.fill" : "speaker.wave.2.fill",
                 model.deaf ? "恢复收听" : "关闭收听并静音", active: !model.deaf) {
                model.deaf.toggle()
                if model.deaf { model.setMuted(true) } else { model.configure() }
            }
            Button { model.leave() } label: {
                Image(systemName: "phone.down.fill").frame(width: 32, height: 26)
            }.buttonStyle(.borderedProminent).tint(.red).help("离开语音").accessibilityLabel("离开语音")
        }
        .padding(.horizontal, 18).padding(.vertical, 13).background(.regularMaterial, in: .rect(cornerRadius: 22))
    }
}
