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

private enum PlayerState { case loading, ready, failed }

/// The reserved frame never changes height, including during retries.
struct InlinePlayer: View {
    @Environment(\.scenePhase) private var phase
    @Environment(Model.self) private var model
    @State private var visible = false
    @State private var retained = false
    @State private var state = PlayerState.loading
    @State private var attempt = 0
    let video: VideoLink

    var body: some View {
        if let url = video.playerURL {
            Color(white: 0.12).aspectRatio(16 / 9, contentMode: .fit)
                .overlay {
                    if (visible || retained) && phase != .background && !model.protected {
                        if state == .failed {
                            Button {
                                attempt += 1
                                state = .loading
                            } label: {
                                Label("加载失败，重试", systemImage: "arrow.clockwise")
                            }.buttonStyle(.bordered).tint(.white)
                        } else {
                            PlayerSurface(video: video, url: url, visible: visible, state: $state)
                                .id(url)
                                .overlay {
                                    if state == .loading {
                                        ProgressView().tint(.white).allowsHitTesting(false)
                                    }
                                }
                                .task(id: attempt) {
                                    try? await Task.sleep(for: .seconds(18))
                                    if !Task.isCancelled && state == .loading { state = .failed }
                                }
                                .onDisappear { if state == .ready { state = .loading } }
                        }
                    }
                }
                .clipShape(.rect(cornerRadius: 10))
                .onScrollVisibilityChange(threshold: 0.01) { visible = $0 }
                .task(id: visible) {
                    if visible { retained = true; return }
                    guard retained else { return }
                    try? await Task.sleep(for: .milliseconds(260))
                    if !Task.isCancelled { retained = false }
                }
                .onDisappear { retained = false; visible = false }
                .transaction { $0.animation = nil }
                .accessibilityLabel("哔哩哔哩视频")
        }
    }
}

private struct PlayerSurface: UIViewRepresentable {
    let video: VideoLink
    let url: URL
    let visible: Bool
    @Binding var state: PlayerState

    final class Policy: NSObject, WKNavigationDelegate, WKUIDelegate {
        let video: VideoLink
        var update: ((PlayerState) -> Void)?
        init(_ video: VideoLink) { self.video = video }

        func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
            guard action.targetFrame?.isMainFrame == true, let target = action.request.url,
                  action.request.httpMethod == "GET", !action.shouldPerformDownload, video.allows(target) else { return .cancel }
            return .allow
        }

        func webView(_ webView: WKWebView, decidePolicyFor response: WKNavigationResponse) async -> WKNavigationResponsePolicy {
            guard response.isForMainFrame, response.canShowMIMEType, let result = response.response as? HTTPURLResponse,
                  result.statusCode == 200, let target = result.url, video.allows(target) else {
                if response.isForMainFrame { update?(.failed) }
                return .cancel
            }
            return .allow
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            // A completed shell alone can be a blank rectangle. Check for
            // the actual player without exposing a message bridge to JS.
            webView.evaluateJavaScript("!!window.player && document.body.offsetHeight > 0") { [weak self] result, _ in
                if result as? Bool == true { self?.update?(.ready) }
            }
        }

        func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
            if (error as NSError).code != NSURLErrorCancelled { update?(.failed) }
        }

        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
            if (error as NSError).code != NSURLErrorCancelled { update?(.failed) }
        }

        func webViewWebContentProcessDidTerminate(_ webView: WKWebView) { update?(.failed) }

        func webView(_ webView: WKWebView, decideMediaCapturePermissionsFor origin: WKSecurityOrigin,
                     initiatedBy frame: WKFrameInfo, type: WKMediaCaptureType) async -> WKPermissionDecision { .deny }
    }

    func makeCoordinator() -> Policy { Policy(video) }

    func makeUIView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.allowsInlineMediaPlayback = true
        config.allowsPictureInPictureMediaPlayback = false
        config.mediaTypesRequiringUserActionForPlayback = .all
        config.preferences.javaScriptCanOpenWindowsAutomatically = false
        // The PC shell can render controls without providing playable media
        // on iPhone. Use the official touch redirect even on desktop-mode iPad.
        config.defaultWebpagePreferences.preferredContentMode = .mobile
        let view = WKWebView(frame: .zero, configuration: config)
        context.coordinator.update = { state = $0 }
        view.navigationDelegate = context.coordinator
        view.uiDelegate = context.coordinator
        view.scrollView.isScrollEnabled = false
        view.allowsLinkPreview = false
        let base = UIColor(white: 0.12, alpha: 1)
        view.isOpaque = true
        view.clipsToBounds = true
        view.backgroundColor = base
        view.scrollView.backgroundColor = base
        view.underPageBackgroundColor = base
        view.load(URLRequest(url: url, timeoutInterval: 16))
        return view
    }

    func updateUIView(_ view: WKWebView, context: Context) {
        if !visible && !view.isHidden { view.pauseAllMediaPlayback() }
        view.isHidden = !visible
    }

    static func dismantleUIView(_ view: WKWebView, coordinator: Policy) {
        coordinator.update = nil
        view.pauseAllMediaPlayback()
        view.stopLoading()
        view.navigationDelegate = nil
        view.uiDelegate = nil
    }
}
