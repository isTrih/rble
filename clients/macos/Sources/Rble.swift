import AppKit
import SwiftUI

private struct Sidebar: View {
    let model: Model
    let account: Account
    @State private var confirming = false

    private func navigation(_ title: String, symbol: String, selected: Bool, indent: Int = 0,
                            count: Int? = nil, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 10) {
                Image(systemName: symbol).frame(width: 18)
                EmojiText(title, size: 16).fontWeight(selected ? .semibold : .regular).lineLimit(1)
                Spacer(minLength: 0)
                if let count { Text(String(count)).font(.caption.monospacedDigit()).foregroundStyle(.secondary) }
            }
            .padding(.leading, CGFloat(min(6, indent)) * 10)
            .padding(.horizontal, 12).frame(height: 35)
            .foregroundStyle(selected ? Color.iris : .primary)
            .background(selected ? Color.iris.opacity(0.12) : Color.clear, in: .rect(cornerRadius: 10))
            .contentShape(.rect)
        }.buttonStyle(.plain)
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Brand().padding(.horizontal, 12).padding(.bottom, 12)
            HStack(spacing: 7) {
                Circle().fill(model.online ? Color.leaf : .orange).frame(width: 8, height: 8)
                Text(model.host).lineLimit(1).truncationMode(.middle)
                if !model.online { Text("重连中").font(.caption) }
            }.font(.callout).foregroundStyle(.secondary).padding(.horizontal, 12).padding(.bottom, 25)
            HStack {
                Text("语音频道").font(.caption.bold()).foregroundStyle(.secondary)
                Spacer()
                if model.connected {
                    Button { model.send("refresh") } label: { Image(systemName: "arrow.clockwise") }
                        .buttonStyle(.plain).foregroundStyle(.secondary).help("刷新成员资料")
                }
            }.padding(.horizontal, 12).padding(.bottom, 8)
            ScrollView {
                LazyVStack(spacing: 3) {
                    if let room = model.room {
                        ForEach(room.channels) { lane in
                            navigation(lane.name, symbol: lane.canEnter == false ? "lock" : "speaker.wave.2",
                                       selected: room.current == lane.id && model.panel == .voice, indent: lane.depth,
                                       count: room.members.lazy.filter { $0.channel == lane.id }.count) {
                                if lane.id == room.current { model.navigate(.voice) } else { model.join(lane.id) }
                            }.disabled(lane.canEnter == false)
                        }
                    } else {
                        navigation("语音大厅", symbol: "headphones", selected: model.panel == .voice) { model.navigate(.voice) }
                    }
                }
            }.scrollBounceBehavior(.basedOnSize)
            Divider().padding(.horizontal, 8).padding(.vertical, 12)
            ForEach(Panel.allCases.filter { $0 != .voice }) { tab in
                navigation(tab.rawValue, symbol: tab.symbol, selected: model.panel == tab) { model.navigate(tab) }
            }
            Divider().padding(.horizontal, 8).padding(.vertical, 13)
            HStack(spacing: 10) {
                Avatar(name: account.nickname, size: 34)
                VStack(alignment: .leading, spacing: 3) {
                    EmojiText(account.nickname).font(.headline).lineLimit(1)
                    Text("Lv.\(account.level)").font(.caption).foregroundStyle(.secondary)
                }
                Spacer(minLength: 0)
                Button { confirming = true } label: {
                    Image(systemName: "rectangle.portrait.and.arrow.right")
                }.buttonStyle(.plain).foregroundStyle(.secondary).help("退出登录")
            }.padding(.horizontal, 7)
                .confirmationDialog("退出当前账号并离开语音？", isPresented: $confirming, titleVisibility: .visible) {
                    Button("退出登录", role: .destructive) { model.release(); model.send("logout") }
                }
        }.padding(.horizontal, 14).padding(.bottom, 19).padding(.top, 40).frame(width: 226)
            .background(.regularMaterial)
    }
}

private struct Library: View {
    let model: Model
    let account: Account
    var body: some View {
        HStack(spacing: 0) {
            Sidebar(model: model, account: account)
            VStack(alignment: .leading, spacing: 16) {
                Banner(model: model)
                if model.sound.inputError || model.sound.outputError {
                    Button {
                        model.navigate(.audio)
                    } label: {
                        Label(model.sound.inputError ? "麦克风不可用，检查设备或权限" : "扬声器不可用，点击选择设备",
                              systemImage: "exclamationmark.triangle")
                    }.buttonStyle(.link).foregroundStyle(.orange)
                }
                if model.panel == .voice { RoomPanel(model: model) }
                else { SettingsPanel(model: model, account: account) }
                if model.connected { VoiceBar(model: model) }
            }.padding(.horizontal, 34).padding(.top, 45).padding(.bottom, 22)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .background(Color(nsColor: .textBackgroundColor))
        }
    }
}

struct Content: View {
    let model: Model
    @Environment(\.accessibilityReduceMotion) var reduceMotion
    var body: some View {
        Group {
            if model.suspended { Color.clear }
            else if let account = model.account { Library(model: model, account: account) }
            else { SignIn(model: model) }
        }
        .frame(minWidth: 850, minHeight: 590)
        .tint(Color.iris)
        .transaction { if model.game || reduceMotion { $0.disablesAnimations = true } }
        .ignoresSafeArea()
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    private var keyboard: Any?
    func applicationDidFinishLaunching(_ notification: Notification) {
        #if DEBUG
        if DebugChecks.startIfRequested() { return }
        #endif
        Model.shared.start()
        keyboard = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .keyUp]) { event in
            let model = Model.shared
            guard event.keyCode == 49, model.ptt, model.panel == .voice, model.connected,
                  !(NSApp.keyWindow?.firstResponder is NSTextView) else { return event }
            if event.type == .keyUp { model.release() }
            else if !event.isARepeat { model.press() }
            return nil
        }
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }
    func applicationWillTerminate(_ notification: Notification) {
        if let keyboard { NSEvent.removeMonitor(keyboard) }
        Model.shared.release()
        rble_close()
    }
    func applicationDidResignActive(_ notification: Notification) { Model.shared.release() }
    func applicationDidHide(_ notification: Notification) { Model.shared.suspend(true) }
    func applicationDidUnhide(_ notification: Notification) { Model.shared.suspend(false) }
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        Model.shared.suspend(false)
        return true
    }
}

private struct Tray: View {
    @Environment(\.openWindow) var openWindow
    let model: Model
    var body: some View {
        if let account = model.account {
            Text(account.nickname + " · " + model.status)
            if model.connected {
                Button(model.muted ? "打开麦克风" : "静音") { model.setMuted(!model.muted) }
                Button("离开语音") { model.leave() }
            } else if model.phase == "offline" {
                Button("加入语音") { model.join() }
            }
            Divider()
        }
        Button("显示 Rble") {
            model.suspend(false)
            openWindow(id: "main")
            NSApp.unhide(nil)
            NSApp.activate(ignoringOtherApps: true)
            NSApp.windows.first(where: { $0.canBecomeMain })?.deminiaturize(nil)
        }
        Divider()
        Button("退出 Rble") { NSApp.terminate(nil) }.keyboardShortcut("q")
    }
}

@main
struct RbleApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) var delegate
    private let model = Model.shared
    var body: some Scene {
        Window("Rble", id: "main") {
            Content(model: model)
                .onAppear { model.suspend(false) }
                .onDisappear { model.suspend(true) }
                .onReceive(NotificationCenter.default.publisher(for: NSWindow.didMiniaturizeNotification)) { note in
                    if (note.object as? NSWindow)?.canBecomeMain == true { model.suspend(true) }
                }
                .onReceive(NotificationCenter.default.publisher(for: NSWindow.didDeminiaturizeNotification)) { _ in model.suspend(false) }
                .onReceive(NSWorkspace.shared.notificationCenter.publisher(for: NSWorkspace.willSleepNotification)) { _ in model.sleep() }
                .onReceive(NSWorkspace.shared.notificationCenter.publisher(for: NSWorkspace.didWakeNotification)) { _ in model.wake() }
        }
        .defaultSize(width: 970, height: 660)
        .windowStyle(.hiddenTitleBar)
        .windowResizability(.contentMinSize)
        .commands {
            CommandMenu("语音") {
                Button(model.muted ? "打开麦克风" : "静音") { model.setMuted(!model.muted) }
                    .keyboardShortcut("m", modifiers: [.command, .shift]).disabled(!model.connected)
                Button("离开语音") { model.leave() }.disabled(!model.connected)
            }
        }
        MenuBarExtra("Rble", systemImage: model.connected ? (model.muted ? "mic.slash" : "waveform") : "headphones") {
            Tray(model: model)
        }
    }
}
