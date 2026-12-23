import SwiftUI
import WebKit

/// Rust strips tracking parameters. A message can never supply a document,
/// arbitrary web origin, script or autoplay preference.
struct VideoLink: Decodable {
    let src, label: String

    var playerURL: URL? {
        guard src.wholeMatch(of: /https:\/\/player\.bilibili\.com\/player\.html\?isOutside=true&bvid=BV1[A-Za-z0-9]{9}&autoplay=0(?:&page=[1-9][0-9]{0,4})?/) != nil else { return nil }
        return URL(string: src, encodingInvalidCharacters: false)
    }

    // The official player replaces itself with the touch player on mobile.
    // Some versions append p for a multi-part video, others retain only page.
    func allows(_ target: URL) -> Bool {
        guard let url = playerURL, let query = url.query else { return false }
        let next = target.absoluteString
        if next == src { return true }
        let mobile = "https://www.bilibili.com/blackboard/webplayer/mbplayer.html?" + query
        if next == mobile { return true }
        guard let page = URLComponents(url: url, resolvingAgainstBaseURL: false)?
            .queryItems?.first(where: { $0.name == "page" })?.value else { return false }
        return next == mobile + "&p=" + page
    }
}

private enum PlayerState { case loading, ready, slow, failed }

/// Owned by this login, not by a recycled LazyVStack row. Only parked
/// players are retained here. Visible players are never evicted by a timer.
final class InlinePlayers {
    private var idle: [PlayerPage] = []

    fileprivate func take(_ video: VideoLink, _ url: URL, _ message: Int64) -> PlayerPage {
        if let index = idle.firstIndex(where: { $0.message == message && $0.video.src == video.src }) {
            let page = idle.remove(at: index)
            page.expiry?.cancel()
            if page.state != .failed { return page }
        }
        return PlayerPage(video, url, message)
    }

    fileprivate func park(_ page: PlayerPage) {
        page.view.pauseAllMediaPlayback()
        guard page.state != .failed, UIApplication.shared.applicationState != .background else {
            page.view.stopLoading()
            return
        }
        if idle.count == 2 { idle.removeFirst().stop() }
        idle.append(page)
        page.expiry = Task { [weak self, weak page] in
            try? await Task.sleep(for: .seconds(90))
            guard !Task.isCancelled, let self, let page else { return }
            idle.removeAll { $0 === page }
            page.view.stopLoading()
        }
    }

    func clear() {
        for page in idle { page.stop() }
        idle.removeAll()
    }
}

/// The reserved frame never changes height, including during retries.
struct InlinePlayer: View {
    @Environment(\.scenePhase) private var phase
    @Environment(Model.self) private var model
    @State private var visible = false
    let video: VideoLink
    let message: Int64

    var body: some View {
        if let url = video.playerURL {
            Color(white: 0.12).aspectRatio(16 / 9, contentMode: .fit)
                .overlay {
                    if visible && phase != .background && !model.protected {
                        PlayingRow(pool: model.players, video: video, url: url, message: message)
                            .id(ObjectIdentifier(model.players))
                    }
                }
                .clipShape(.rect(cornerRadius: 10))
                .onScrollVisibilityChange(threshold: 0.01) { visible = $0 }
                .onDisappear { visible = false }
                .transaction { $0.animation = nil }
                .accessibilityLabel("哔哩哔哩视频")
        }
    }
}

private struct PlayingRow: View {
    let pool: InlinePlayers
    let video: VideoLink
    let url: URL
    let message: Int64
    @State private var current: PlayerPage?

    var body: some View {
        ZStack {
            if let page = current {
                if page.state != .failed {
                    PlayerSurface(view: page.view)
                        .id(ObjectIdentifier(page))
                        .task {
                            // Script startup can finish well after navigation.
                            for seconds in [0, 1, 2, 4, 8, 15, 30] {
                                try? await Task.sleep(for: .seconds(seconds))
                                guard !Task.isCancelled, page.state != .ready, page.state != .failed else { return }
                                page.check()
                            }
                            if page.state == .loading { page.state = .slow }
                        }
                }
                if page.state == .loading {
                    ProgressView().tint(.white).allowsHitTesting(false)
                } else if page.state != .ready {
                    Button {
                        page.stop()
                        current = PlayerPage(video, url, message)
                    } label: {
                        Label(page.state == .failed ? "加载失败，重试" : "加载较慢，重试", systemImage: "arrow.clockwise")
                    }.buttonStyle(.bordered).tint(.white)
                    .frame(maxHeight: .infinity, alignment: page.state == .failed ? .center : .top)
                }
            }
        }
        .onAppear { if current == nil { current = pool.take(video, url, message) } }
        .onDisappear {
            if let page = current { pool.park(page) }
            current = nil
        }
    }
}

private struct PlayerSurface: UIViewRepresentable {
    let view: WKWebView

    func makeUIView(context: Context) -> UIView {
        let container = UIView()
        view.translatesAutoresizingMaskIntoConstraints = false
        container.addSubview(view)
        NSLayoutConstraint.activate([
            view.leadingAnchor.constraint(equalTo: container.leadingAnchor),
            view.trailingAnchor.constraint(equalTo: container.trailingAnchor),
            view.topAnchor.constraint(equalTo: container.topAnchor),
            view.bottomAnchor.constraint(equalTo: container.bottomAnchor)
        ])
        return container
    }

    func updateUIView(_ container: UIView, context: Context) {}

    static func dismantleUIView(_ container: UIView, coordinator: ()) {
        container.subviews.first?.removeFromSuperview()
    }
}

@MainActor @Observable private final class PlayerPage: NSObject, WKNavigationDelegate, WKUIDelegate {
    let message: Int64
    let video: VideoLink
    let view: WKWebView
    var state = PlayerState.loading
    @ObservationIgnored var expiry: Task<Void, Never>?

    init(_ video: VideoLink, _ url: URL, _ message: Int64) {
        self.message = message
        self.video = video
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.allowsInlineMediaPlayback = true
        config.allowsPictureInPictureMediaPlayback = false
        config.mediaTypesRequiringUserActionForPlayback = .all
        config.preferences.javaScriptCanOpenWindowsAutomatically = false
        // The PC shell can render controls without providing playable media
        // on iPhone. Use the official touch redirect even on desktop-mode iPad.
        config.defaultWebpagePreferences.preferredContentMode = .mobile
        view = WKWebView(frame: .zero, configuration: config)
        super.init()
        view.navigationDelegate = self
        view.uiDelegate = self
        view.scrollView.isScrollEnabled = false
        view.allowsLinkPreview = false
        let base = UIColor(white: 0.12, alpha: 1)
        view.isOpaque = true
        view.clipsToBounds = true
        view.backgroundColor = base
        view.scrollView.backgroundColor = base
        view.underPageBackgroundColor = base
        view.load(URLRequest(url: url, timeoutInterval: 60))
    }

    func stop() {
        expiry?.cancel()
        view.pauseAllMediaPlayback()
        view.stopLoading()
    }

    func check() {
        guard state == .loading || state == .slow else { return }
        view.evaluateJavaScript("!!(document.querySelector('video') || (window.player && document.body?.offsetHeight > 0))") { [weak self] result, _ in
            guard let self, state != .failed, result as? Bool == true else { return }
            state = .ready
        }
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
        guard action.targetFrame?.isMainFrame == true, let target = action.request.url,
              action.request.httpMethod == "GET", !action.shouldPerformDownload, video.allows(target) else { return .cancel }
        return .allow
    }

    func webView(_ webView: WKWebView, decidePolicyFor response: WKNavigationResponse) async -> WKNavigationResponsePolicy {
        guard response.isForMainFrame, response.canShowMIMEType, let result = response.response as? HTTPURLResponse,
              result.statusCode == 200, let target = result.url, video.allows(target) else {
            if response.isForMainFrame { state = .failed }
            return .cancel
        }
        return .allow
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        check()
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        if (error as NSError).code != NSURLErrorCancelled { state = .failed }
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        if (error as NSError).code != NSURLErrorCancelled { state = .failed }
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) { state = .failed }

    func webView(_ webView: WKWebView, decideMediaCapturePermissionsFor origin: WKSecurityOrigin,
                 initiatedBy frame: WKFrameInfo, type: WKMediaCaptureType) async -> WKPermissionDecision { .deny }
}
