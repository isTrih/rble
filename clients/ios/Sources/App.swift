import AVFAudio
import Combine
import SwiftUI

// Sheets are separate presentation layers. Shield each one before iOS
// captures an app-switcher snapshot, including a nested card editor.
private struct PrivacyShield: ViewModifier {
    @Environment(Model.self) private var model
    func body(content: Content) -> some View {
        content
            .accessibilityHidden(model.protected)
            .overlay {
                if model.protected {
                    Color(uiColor: .systemBackground).ignoresSafeArea()
                }
            }
    }
}

extension View {
    func privacyShield() -> some View { modifier(PrivacyShield()) }
}

@main struct RbleApp: App {
    @State private var model = Model.shared
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            Group {
                if model.account == nil { SignInView() }
                else { Lounge() }
            }
            .environment(model)
            .tint(.iris)
            .safeAreaInset(edge: .top, spacing: 0) {
                if !model.message.isEmpty {
                    Notice(text: model.message, failed: model.failed) { model.clearMessage() }
                }
            }
            .overlay {
                if model.protected {
                    ZStack {
                        Color(uiColor: .systemBackground).ignoresSafeArea()
                        Bird(size: 100)
                    }
                    .accessibilityHidden(true)
                }
            }
            .task {
                model.start()
                #if DEBUG && targetEnvironment(simulator)
                DebugChecks.runIfRequested(model)
                #endif
            }
            .onChange(of: phase, initial: true) { _, state in
                model.protect(state != .active)
                if state == .background { model.enterBackground(); Glyphs.clear() }
                if state == .active { model.resume() }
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
