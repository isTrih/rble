import SwiftUI
import WebKit

/// Supplied by the local Rust link recognizer, never by a message author.
struct VideoLink: Decodable {
    let src, label: String

    var playerURL: URL? {
        guard src.wholeMatch(of: /https:\/\/player\.bilibili\.com\/player\.html\?isOutside=true&bvid=BV1[A-Za-z0-9]{9}&autoplay=0(?:&page=[1-9][0-9]{0,4})?/) != nil else { return nil }
        return URL(string: src, encodingInvalidCharacters: false)
    }
}

/// The aspect ratio is reserved before WebKit exists, so loading or removing
/// an offscreen video never changes the reader's scroll position.
struct InlinePlayer: View {
    @Environment(\.scenePhase) private var phase
    @Environment(Model.self) private var model
    @State private var visible = false
    let video: VideoLink

    var body: some View {
        if let url = video.playerURL {
            Color.black.aspectRatio(16 / 9, contentMode: .fit)
                .overlay {
                    if visible && phase != .background && !model.protected {
                        PlayerSurface(url: url).id(url)
                    }
                }
                .clipShape(.rect(cornerRadius: 10))
                .onScrollVisibilityChange(threshold: 0.01) { visible = $0 }
                .accessibilityLabel("哔哩哔哩视频")
        }
    }
}

private struct PlayerSurface: UIViewRepresentable {
    let url: URL

    final class Policy: NSObject, WKNavigationDelegate, WKUIDelegate {
        let url: URL
        init(_ url: URL) { self.url = url }

        func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
            guard let frame = action.targetFrame, let target = action.request.url,
                  !action.shouldPerformDownload else { return .cancel }
            if frame.isMainFrame { return target.absoluteString == "about:blank" ? .allow : .cancel }
            return target == url ? .allow : .cancel
        }

        func webView(_ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin,
                     initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType) async -> WKPermissionDecision {
            .deny
        }
    }

    func makeCoordinator() -> Policy { Policy(url) }

    func makeUIView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.allowsInlineMediaPlayback = true
        config.allowsPictureInPictureMediaPlayback = false
        config.mediaTypesRequiringUserActionForPlayback = .all
        config.preferences.javaScriptCanOpenWindowsAutomatically = false
        let view = WKWebView(frame: .zero, configuration: config)
        view.navigationDelegate = context.coordinator
        view.uiDelegate = context.coordinator
        view.scrollView.isScrollEnabled = false
        view.allowsLinkPreview = false
        view.isOpaque = false
        let src = url.absoluteString.replacingOccurrences(of: "&", with: "&amp;")
        view.loadHTMLString("""
            <!doctype html><meta name="viewport" content="width=device-width,initial-scale=1">
            <meta http-equiv="Content-Security-Policy" content="default-src 'none'; frame-src https://player.bilibili.com; style-src 'unsafe-inline'">
            <style>body{margin:0;background:#111}iframe{border:0;width:100%;height:100%;position:absolute}</style>
            <iframe src="\(src)" title="哔哩哔哩视频" sandbox="allow-scripts allow-same-origin" referrerpolicy="no-referrer" allowfullscreen></iframe>
            """, baseURL: nil)
        return view
    }

    func updateUIView(_ view: WKWebView, context: Context) {}

    static func dismantleUIView(_ view: WKWebView, coordinator: Policy) {
        view.pauseAllMediaPlayback()
        view.stopLoading()
        view.navigationDelegate = nil
        view.uiDelegate = nil
        view.loadHTMLString("", baseURL: nil)
    }
}
