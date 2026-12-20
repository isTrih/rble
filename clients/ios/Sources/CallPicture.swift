import AVKit
import SwiftUI

/// A live participant view for the active VoIP call. Rendering is driven by
/// actual roster and speaking transitions. No camera, media player or loop.
struct CallScene: Equatable {
    let channel: String
    let members: Int
    let entered: Date
    let speakers: [String]
    let connected: Bool
    let muted: Bool
    let interrupted: Bool

    init(_ model: Model, visit: ChannelVisit) {
        channel = visit.name
        members = visit.count
        entered = visit.entered
        speakers = model.room?.participants.filter { model.talking.contains($0.session) }.prefix(3).map(\.display) ?? []
        connected = model.connected
        muted = model.audio.muted
        interrupted = model.interrupted
    }
}

private struct ParticipantView: View {
    let scene: CallScene
    var body: some View {
        ZStack {
            Color(red: 0.96, green: 0.97, blue: 1).ignoresSafeArea()
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Image(systemName: scene.interrupted ? "waveform.slash" : "waveform").foregroundStyle(Color.leaf)
                    Text(scene.channel).font(.title3.bold()).lineLimit(1)
                    Spacer(minLength: 6)
                    Image(systemName: scene.muted ? "mic.slash.fill" : "mic.fill").foregroundStyle(.secondary)
                }
                if !scene.connected || scene.interrupted {
                    Text(scene.interrupted ? "音频暂停" : "正在重连").foregroundStyle(Color(red: 0.63, green: 0.27, blue: 0.02))
                } else if !scene.speakers.isEmpty {
                    Label(scene.speakers.joined(separator: "、"), systemImage: "speaker.wave.2.fill")
                        .lineLimit(1).foregroundStyle(Color.leaf)
                } else { Text("语音通话中").foregroundStyle(.secondary) }
                HStack {
                    Text("\(scene.members) 人")
                    Spacer()
                    Text("\(scene.entered, style: .time) 加入")
                }.font(.subheadline.monospacedDigit()).foregroundStyle(.secondary)
            }.padding(.horizontal, 20).padding(.vertical, 10).minimumScaleFactor(0.7)
        }.preferredColorScheme(.light)
    }
}

struct PictureAnchor: UIViewRepresentable {
    let controller: CallPicture
    let content: CallScene
    let automatic: Bool

    func makeUIView(context: Context) -> UIView {
        let view = UIView()
        view.isUserInteractionEnabled = false
        return view
    }
    func updateUIView(_ view: UIView, context: Context) {
        controller.update(view, content, automatic: automatic)
    }
}

final class CallPicture: NSObject, AVPictureInPictureControllerDelegate {
    private var pip: AVPictureInPictureController?
    private weak var anchor: UIView?
    private var host: UIHostingController<ParticipantView>?
    private var last: CallScene?
    private(set) var failed = false
    var supported: Bool { AVPictureInPictureController.isPictureInPictureSupported() }
    var active: Bool { pip?.isPictureInPictureActive == true }
    var possible: Bool { pip?.isPictureInPicturePossible == true }

    func update(_ view: UIView, _ scene: CallScene, automatic: Bool) {
        guard supported else { return }
        if anchor !== view || pip == nil {
            close()
            let call = AVPictureInPictureVideoCallViewController()
            call.overrideUserInterfaceStyle = .light
            call.preferredContentSize = CGSize(width: 312, height: 154)
            let host = UIHostingController(rootView: ParticipantView(scene: scene))
            host.safeAreaRegions = []
            call.addChild(host)
            host.view.frame = call.view.bounds
            host.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
            call.view.addSubview(host.view)
            host.didMove(toParent: call)
            let source = AVPictureInPictureController.ContentSource(activeVideoCallSourceView: view, contentViewController: call)
            let controller = AVPictureInPictureController(contentSource: source)
            controller.delegate = self
            pip = controller
            self.host = host
            anchor = view
            failed = false
        } else if last != scene {
            host?.rootView = ParticipantView(scene: scene)
        }
        last = scene
        self.automatic(automatic)
    }
    func automatic(_ enabled: Bool) {
        if let pip, pip.canStartPictureInPictureAutomaticallyFromInline != enabled {
            pip.canStartPictureInPictureAutomaticallyFromInline = enabled
        }
    }
    func start() -> Bool {
        guard let pip, pip.isPictureInPicturePossible else { return false }
        pip.startPictureInPicture()
        return true
    }
    func foreground() {
        if active { pip?.stopPictureInPicture() }
    }
    func close() {
        pip?.delegate = nil
        pip?.canStartPictureInPictureAutomaticallyFromInline = false
        pip?.stopPictureInPicture()
        pip?.contentSource = nil
        pip = nil
        host = nil
        last = nil
        anchor = nil
    }
    func pictureInPictureController(_ pictureInPictureController: AVPictureInPictureController,
                                    failedToStartPictureInPictureWithError error: any Error) {
        failed = true
        if !Model.shared.protected { Model.shared.error("画中画暂不可用，语音仍在继续。") }
    }
    func pictureInPictureController(_ pictureInPictureController: AVPictureInPictureController,
                                    restoreUserInterfaceForPictureInPictureStopWithCompletionHandler completionHandler: @escaping (Bool) -> Void) {
        completionHandler(Model.shared.inCall)
    }
}
