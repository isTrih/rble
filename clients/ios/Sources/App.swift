import AVFAudio
import Combine
import SwiftUI

extension Color {
    static func artwork(_ rgb: UInt32) -> Color {
        Color(.sRGB, red: Double(rgb >> 16 & 255) / 255,
              green: Double(rgb >> 8 & 255) / 255, blue: Double(rgb & 255) / 255)
    }
}

extension ServerTheme {
    var activeColor: Color { accent.map(Color.artwork) ?? .iris }
    var surface: Color { tint.map(Color.artwork) ?? .softIris }
    var design: Font.Design {
        switch font {
        case "rounded": .rounded
        case "mono": .monospaced
        default: .default
        }
    }
}

// A sheet has its own presentation layer above the root notices.
extension View {
    func withNotices() -> some View { overlay(alignment: .top) { NoticeLayer() } }
}

// Put an optional cover over the whole window immediately before the system
// takes its switcher snapshot. This also covers presented sheets, without
// rebuilding navigation or hiding the app when Control Center appears.
final class SwitcherPreview {
    private var cover: UIView?
    var covered: Bool { cover?.superview != nil }

    func hide(in window: UIWindow?, enabled: Bool) {
        guard enabled, let window, !covered else { return }
        let view = UIView(frame: window.bounds)
        view.backgroundColor = .systemBackground
        view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.isUserInteractionEnabled = false
        window.addSubview(view)
        cover = view
    }

    func restore() {
        cover?.removeFromSuperview()
        cover = nil
    }
}

@main struct RbleApp: App {
    @State private var model = Model.shared
    @State private var preview = SwitcherPreview()
    @AppStorage("hideInSwitcher") private var hideInSwitcher = false
    @Environment(\.scenePhase) private var phase
    @AppStorage("followServerIcon") private var followIcon = false
    @AppStorage("usingServerIcon") private var managedIcon = false

    private var iconTarget: String? {
        guard phase == .active, !model.inCall, !model.busy else { return nil }
        if !followIcon { return managedIcon ? "default" : nil }
        if model.account == nil { return managedIcon && !model.resumable ? "default" : nil }
        return model.theme.revision < 0 ? nil : model.theme.presetIconId
    }

    private func syncIcon() async {
        let app = UIApplication.shared
        guard let target = iconTarget, app.supportsAlternateIcons else { return }
        let name = ["mint": "Mint", "sunset": "Sunset"][target]
        guard app.alternateIconName != name else { managedIcon = name != nil; return }
        do {
            try await Task.sleep(for: .milliseconds(650))
            guard iconTarget == target else { return }
            try await app.setAlternateIconName(name)
            managedIcon = name != nil
        } catch is CancellationError {
            return
        } catch {
            model.error("系统未能更换图标，已保留原图标。")
        }
    }

    var body: some Scene {
        WindowGroup {
            Group {
                if model.account == nil { SignInView() }
                else { Lounge() }
            }
            .overlay(alignment: .top) { NoticeLayer() }
            .environment(model)
            .tint(model.theme.activeColor)
            .fontDesign(model.theme.design)
            .preferredColorScheme(.light)
            .task(id: iconTarget) { await syncIcon() }
            .onReceive(NotificationCenter.default.publisher(for: UIScene.didEnterBackgroundNotification)) { note in
                guard let scene = note.object as? UIWindowScene else { return }
                preview.hide(in: scene.keyWindow, enabled: hideInSwitcher)
            }
            .onReceive(NotificationCenter.default.publisher(for: UIScene.willEnterForegroundNotification)) { _ in
                preview.restore()
            }
            .task {
                model.start()
                #if DEBUG && targetEnvironment(simulator)
                DebugChecks.runIfRequested(model)
                #endif
            }
            .onChange(of: phase, initial: true) { _, state in
                model.protect(state != .active)
                if state == .background {
                    model.send("lifecycle", ["state": "hidden"])
                    model.enterBackground()
                    Glyphs.clear()
                }
                if state == .active {
                    if model.account != nil { model.send("lifecycle", ["state": "shown"]) }
                    preview.restore()
                    model.resume()
                }
            }
            .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.interruptionNotification)
                .receive(on: DispatchQueue.main)) { note in
                guard let value = note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt,
                      let type = AVAudioSession.InterruptionType(rawValue: value) else { return }
                let flags = note.userInfo?[AVAudioSessionInterruptionOptionKey] as? UInt ?? 0
                let resume = AVAudioSession.InterruptionOptions(rawValue: flags).contains(.shouldResume)
                let reason = note.userInfo?[AVAudioSessionInterruptionReasonKey] as? UInt
                if type == .began && reason == AVAudioSession.InterruptionReason.routeDisconnected.rawValue {
                    model.routeNotice(disconnected: true, added: false)
                    return
                }
                model.interruption(began: type == .began, shouldResume: resume)
            }
            .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.availableInputsChangeNotification)
                .receive(on: DispatchQueue.main)) { _ in model.inputsChanged() }
            .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.routeChangeNotification)
                .receive(on: DispatchQueue.main)) { note in
                let value = note.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt ?? 0
                let reason = AVAudioSession.RouteChangeReason(rawValue: value)
                let previous = note.userInfo?[AVAudioSessionRouteChangePreviousRouteKey] as? AVAudioSessionRouteDescription
                let current = AVAudioSession.sharedInstance().currentRoute
                let lost = reason == .oldDeviceUnavailable && CallRoute.lostAccessory(
                    previous: previous?.outputs.first?.portType, current: current.outputs.first?.portType,
                    input: current.inputs.first?.portType, selectingPhone: model.selectingPhone)
                model.routeNotice(disconnected: lost, added: reason == .newDeviceAvailable)
            }
            .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.mediaServicesWereLostNotification)
                .receive(on: DispatchQueue.main)) { _ in
                model.interruption(began: true)
            }
            .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.mediaServicesWereResetNotification)
                .receive(on: DispatchQueue.main)) { _ in
                model.interruption(began: true)
                model.interruption(began: false, shouldResume: true)
            }
            .onReceive(NotificationCenter.default.publisher(for: UIApplication.didReceiveMemoryWarningNotification)) { _ in
                Glyphs.clear()
            }
        }
    }
}
