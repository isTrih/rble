import AVKit
import SwiftUI

struct MediaViewer: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    let file: Attachment
    var album: [Attachment] = []
    @State private var destinations = false
    private var current: Attachment {
        album.first { $0.uploadId == model.files.opening } ?? file
    }

    private func move(_ step: Int) {
        guard model.files.forwarding == nil, let position = album.firstIndex(of: current),
              let id = album[(position + step + album.count) % album.count].uploadId else { return }
        model.files.open(id)
    }

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()
            if let item = model.files.opened, item.id == current.uploadId {
                if item.video {
                    Movie(url: item.url, inCall: model.inCall)
                } else {
                    ZoomPicture(url: item.url) { dismiss() }.id(item.id)
                }
            } else {
                VStack(spacing: 16) {
                    if let value = model.files.progress {
                        ProgressView(value: value).tint(.white).frame(width: 160)
                        Text(value, format: .percent.precision(.fractionLength(0))).monospacedDigit()
                    } else { ProgressView().tint(.white) }
                    Button("取消") { dismiss() }.buttonStyle(.bordered)
                }.foregroundStyle(.white)
            }
        }
        .safeAreaInset(edge: .top, spacing: 0) {
            HStack {
                Button("关闭", systemImage: "xmark") { dismiss() }.labelStyle(.iconOnly)
                    .frame(width: 44, height: 44)
                Spacer()
                Button("转发", systemImage: "arrowshape.turn.up.right") { destinations = true }
                    .frame(minHeight: 44)
                    .disabled(model.files.opened == nil || model.files.forwarding != nil)
            }.padding(.horizontal).tint(.white).foregroundStyle(.white).background(.black)
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if let position = album.firstIndex(of: current) {
                HStack(spacing: 16) {
                    PhotoStep(previous: true) { move(-1) }
                    Text("\(position + 1) / \(album.count)").monospacedDigit()
                    PhotoStep { move(1) }
                }.labelStyle(.iconOnly).tint(.white).foregroundStyle(.white).background(.black)
                    .disabled(model.files.forwarding != nil || destinations)
            }
        }
        .onChange(of: model.files.opening, initial: true) { _, id in
            if id == nil || id != current.uploadId { destinations = false; dismiss() }
        }
        .sheet(isPresented: $destinations) {
            ForwardDestinations().withNotices()
        }
    }
}

private struct ForwardDestinations: View {
    @Environment(Model.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var query = ""

    var body: some View {
        let places = (model.places ?? []).filter {
            $0.id != nil && $0.canBrowse && !$0.voiceOnly && !$0.forum &&
            (query.isEmpty || $0.name.localizedCaseInsensitiveContains(query))
        }
        NavigationStack {
            List(places, id: \.instance) { place in
                Button {
                    model.files.forward(to: place)
                } label: {
                    Label {
                        Glyphs.label(place.name)
                    } icon: {
                        Image(systemName: place.icon).foregroundStyle(Color.iris)
                    }.frame(minHeight: 32)
                }.disabled(model.files.forwarding != nil)
            }
            .overlay { if places.isEmpty { ContentUnavailableView("没有可转发的会话", systemImage: "bubble.left") } }
            .searchable(text: $query, prompt: "频道或私聊")
            .navigationTitle("转发到").navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("取消") { dismiss() } }
                if model.files.forwarding != nil { ToolbarItem(placement: .confirmationAction) { ProgressView() } }
            }
            .onChange(of: model.files.opening) { _, id in if id == nil { dismiss() } }
        }.presentationDetents([.medium, .large])
    }
}

// The call owns the process audio session and the only PiP presentation.
private struct Movie: UIViewControllerRepresentable {
    let url: URL
    let inCall: Bool
    func makeUIViewController(context: Context) -> AVPlayerViewController {
        let controller = AVPlayerViewController()
        controller.allowsPictureInPicturePlayback = false
        controller.allowsVideoFrameAnalysis = false
        let asset = AVURLAsset(url: url, options: [
            AVURLAssetReferenceRestrictionsKey: AVAssetReferenceRestrictions.forbidAll.rawValue
        ])
        let player = AVPlayer(playerItem: AVPlayerItem(asset: asset))
        player.allowsExternalPlayback = false
        player.audiovisualBackgroundPlaybackPolicy = .pauses
        player.isMuted = inCall
        controller.player = player
        player.play()
        return controller
    }
    func updateUIViewController(_ controller: AVPlayerViewController, context: Context) {
        if inCall { controller.player?.isMuted = true }
    }
    static func dismantleUIViewController(_ controller: AVPlayerViewController, coordinator: ()) {
        controller.player?.pause()
        controller.player?.replaceCurrentItem(with: nil)
        controller.player = nil
    }
}

private struct ZoomPicture: UIViewRepresentable {
    let url: URL
    let close: () -> Void
    final class Coordinator: NSObject, UIScrollViewDelegate, UIGestureRecognizerDelegate {
        let image = UIImageView()
        let close: () -> Void
        init(close: @escaping () -> Void) { self.close = close }

        // Convert the touch into the image view's space so zoom, panning and
        // rotation cannot turn a tap on the picture into a dismissal.
        func gestureRecognizer(_ gesture: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
            guard let tap = gesture as? UITapGestureRecognizer, let size = image.image?.size else { return false }
            let picture = AVMakeRect(aspectRatio: size, insideRect: image.bounds)
            let inside = picture.contains(touch.location(in: image))
            return tap.numberOfTapsRequired == 1 ? !inside : inside
        }
        @objc func closeOutside() { close() }
        func viewForZooming(in scrollView: UIScrollView) -> UIView? { image }
        @objc func toggle(_ tap: UITapGestureRecognizer) {
            guard let scroll = tap.view as? UIScrollView else { return }
            if scroll.zoomScale > 1 {
                scroll.setZoomScale(1, animated: true)
            } else {
                let at = tap.location(in: image)
                let size = CGSize(width: scroll.bounds.width / 2.5, height: scroll.bounds.height / 2.5)
                scroll.zoom(to: CGRect(x: at.x - size.width / 2, y: at.y - size.height / 2,
                                       width: size.width, height: size.height), animated: true)
            }
        }
    }
    func makeCoordinator() -> Coordinator { Coordinator(close: close) }
    func makeUIView(context: Context) -> UIScrollView {
        let view = UIScrollView()
        view.delegate = context.coordinator
        view.maximumZoomScale = 6
        view.showsHorizontalScrollIndicator = false
        view.showsVerticalScrollIndicator = false
        view.contentInsetAdjustmentBehavior = .never
        let image = context.coordinator.image
        image.contentMode = .scaleAspectFit
        image.image = UIImage(contentsOfFile: url.path)
        image.isAccessibilityElement = true
        image.accessibilityLabel = "图片"
        image.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(image)
        NSLayoutConstraint.activate([
            image.leadingAnchor.constraint(equalTo: view.contentLayoutGuide.leadingAnchor),
            image.topAnchor.constraint(equalTo: view.contentLayoutGuide.topAnchor),
            image.trailingAnchor.constraint(equalTo: view.contentLayoutGuide.trailingAnchor),
            image.bottomAnchor.constraint(equalTo: view.contentLayoutGuide.bottomAnchor),
            image.widthAnchor.constraint(equalTo: view.frameLayoutGuide.widthAnchor),
            image.heightAnchor.constraint(equalTo: view.frameLayoutGuide.heightAnchor)
        ])
        let doubleTap = UITapGestureRecognizer(target: context.coordinator, action: #selector(Coordinator.toggle(_:)))
        doubleTap.numberOfTapsRequired = 2
        doubleTap.delegate = context.coordinator
        view.addGestureRecognizer(doubleTap)
        let singleTap = UITapGestureRecognizer(target: context.coordinator, action: #selector(Coordinator.closeOutside))
        singleTap.delegate = context.coordinator
        view.addGestureRecognizer(singleTap)
        return view
    }
    func updateUIView(_ view: UIScrollView, context: Context) {}
}
