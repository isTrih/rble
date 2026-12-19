import AVFAudio
import Combine
import SwiftUI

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

    var body: some Scene {
        WindowGroup {
            Group {
                if model.account == nil { SignInView() }
                else { Lounge() }
            }
            .overlay(alignment: .top) { NoticeLayer() }
            .environment(model)
            .tint(.iris)
            .preferredColorScheme(.light)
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
                    model.routeChanged(disconnected: true)
                    return
                }
                model.interruption(began: type == .began, shouldResume: resume)
            }
            .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.routeChangeNotification)
                .receive(on: DispatchQueue.main)) { note in
                let value = note.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt ?? 0
                let reason = AVAudioSession.RouteChangeReason(rawValue: value)
                model.routeChanged(disconnected: reason == .oldDeviceUnavailable, added: reason == .newDeviceAvailable)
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
