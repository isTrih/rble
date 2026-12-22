//! Client-side recognition only. Parsing a message does not fetch previews,
//! modify the original text, or publish destinations to the community.
use linkify::{LinkFinder, LinkKind};
use std::ops::Range;
use url::Url;

const MAX_URL: usize = 2048;
pub const MAX_LINKS: usize = 32;

/// The same check is used for rendering and before invoking an OS handler.
/// App links are allowed only as visible, literal scheme:// destinations.
pub fn destination(raw: &str) -> Option<Url> {
    let (scheme, tail) = raw.split_once("://")?;
    if raw.len() > MAX_URL || scheme.len() < 2
        || raw.contains(['\\', '"', '<', '>', '\u{200b}', '\u{feff}'])
        || raw.chars().any(|c| c.is_whitespace() || c.is_control()
            || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        || raw.as_bytes().windows(3).any(|w| matches!(w, b"%00" | b"%0a" | b"%0A" | b"%0d" | b"%0D"))
    {
        return None;
    }
    // Web URLs require a host before normalization. Apps may use an empty
    // authority (e.g. myapp:///screen) or a bare launcher like weixin://.
    let authority = tail.split(['/', '?', '#']).next()?;
    if authority.contains('@') || authority.ends_with(':') {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    if (matches!(
        url.scheme(),
        "http" | "https" | "ws" | "wss" | "ftp" | "ssh"
    ) && (authority.is_empty() || url.host().is_none()))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.as_str().len() > MAX_URL
        || matches!(
            url.scheme(),
            "file"
                | "filesystem"
                | "smb"
                | "afp"
                | "nfs"
                | "javascript"
                | "vbscript"
                | "data"
                | "blob"
                | "about"
                | "view-source"
                | "chrome"
                | "chrome-extension"
                | "edge"
                | "resource"
                | "content"
                | "intent"
                | "android-app"
                | "android.resource"
                | "shell"
                | "search"
                | "search-ms"
                | "powershell"
                | "cmd"
                | "x-apple.systempreferences"
                | "x-apple.systemsettings"
                | "prefs"
                | "app-prefs"
                | "shortcuts"
                | "x-apple.script"
                | "applescript"
        )
        || url.scheme().starts_with("ms-")
    {
        return None;
    }
    Some(url)
}

/// This public lobby serves HTTP. Only the published literal origin may
/// produce an automatic request. Never use a user-supplied host or port.
pub const TABLE_ORIGIN: &str = "http://8.131.77.219:16531";

pub fn table_code(value: &str) -> bool {
    (3..=5).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_alphanumeric())
}

pub fn table_invite(raw: &str) -> Option<String> {
    let rest = raw.strip_prefix(TABLE_ORIGIN)?;
    let code = rest
        .strip_prefix('/')
        .unwrap_or(rest)
        .strip_prefix("?room=")?;
    table_code(code).then(|| code.to_ascii_uppercase())
}

pub const UU_HEADER: &str = "【网易UU远程】";
pub const UU_LABEL: &str = "[网易 UU 远程协助]";

/// Parse the original clipboard text only. A Markdown label or an unrelated
/// URL must never gain a trusted remote-assistance action. No preview fetch.
pub fn uu_invite(text: &str) -> Option<[&str; 3]> {
    fn value(s: &str) -> Option<&str> {
        s.trim().strip_prefix([':', '：']).map(str::trim)
    }
    if text.len() > 768 {
        return None;
    }
    let (intro, rest) = text.trim().strip_prefix(UU_HEADER)?.split_once("设备ID")?;
    let intro = intro.replace([' ', '\n', '\r', '\t', '\u{3000}'], "");
    let action = intro
        .strip_prefix("完整复制本消息，打开UU远程")?
        .trim_end_matches('。')
        .strip_suffix("即可对我发起远程协助")?;
    if !matches!(action, "「开始协助」" | "“开始协助”" | "【开始协助】") {
        return None;
    }
    let (device, rest) = rest.split_once("设备验证码")?;
    let (code, target) = rest.split_once("点击链接可直接发起远程协助")?;
    let (device, code, target) = (value(device)?, value(code)?, value(target)?);
    let slug = target.strip_prefix("https://uuyc.163.com/invite/")?;
    if !(6..=16).contains(&device.len())
        || !device.bytes().all(|b| b.is_ascii_digit())
        || !(4..=16).contains(&code.len())
        || !code.bytes().all(|b| b.is_ascii_alphanumeric())
        || !(16..=64).contains(&slug.len())
        || !slug
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return None;
    }
    Some([device, code, target])
}

/// Rebuild an official player URL from a checked public BV link. Never send
/// a pasted query, referring page, access token or tracking parameters to it.
#[cfg(not(target_os = "watchos"))]
pub fn bilibili(target: &str, text: &str) -> Option<crate::chat::VideoLink> {
    let url = destination(target)?;
    if !matches!(url.scheme(), "https" | "http")
        || url.port().is_some()
        || !matches!(
            url.domain()?,
            "www.bilibili.com" | "bilibili.com" | "m.bilibili.com"
        )
    {
        return None;
    }
    let path = url.path().strip_prefix("/video/")?;
    let bv = path.strip_suffix('/').unwrap_or(path);
    if bv.len() != 12 || !bv.starts_with("BV1") || !bv.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let page = url
        .query_pairs()
        .find(|(key, _)| key == "p")
        .and_then(|(_, value)| value.parse::<u16>().ok())
        .filter(|p| *p > 1);
    let mut src =
        format!("https://player.bilibili.com/player.html?isOutside=true&bvid={bv}&autoplay=0");
    if let Some(page) = page {
        src.push_str(&format!("&page={page}"));
    }
    let label = if destination(text).as_ref() == Some(&url) {
        format!(
            "哔哩哔哩 · {bv}{}",
            page.map(|p| format!(" · P{p}")).unwrap_or_default()
        )
    } else {
        text.to_owned()
    };
    Some(crate::chat::VideoLink { src, label })
}

/// Byte ranges always refer to the original UTF-8 string, even when the
/// canonical destination uses a different spelling (e.g. an IDN host).
pub fn find(text: &str) -> Vec<(Range<usize>, String)> {
    let mut links = Vec::new();
    if !text.contains("://") {
        return links;
    }
    let mut finder = LinkFinder::new();
    finder.kinds(&[LinkKind::Url]);
    // Chinese messages frequently omit spaces around quoted URLs.
    const PUNCTUATION: &[char] = &[
        '，', '。', '、', '！', '？', '：', '；', '（', '）', '【', '】', '《', '》', '「', '」',
        '『', '』', '“', '”', '‘', '’', '…',
    ];
    let separator = |c: char| c.is_whitespace() || PUNCTUATION.contains(&c);
    let mut start = 0;
    for part in text.split_inclusive(separator) {
        let word = part.trim_end_matches(separator);
        if word.contains("://") {
            // linkify expects a slash or query before a fragment and a
            // nonempty authority. Map separators without moving UTF-8 byte
            // offsets. Never use the scan copy as a destination.
            let mut scan = std::borrow::Cow::Borrowed(word);
            if word.contains('#') {
                scan = word.replace('#', "?").into();
            }
            if word.ends_with("://") {
                scan.to_mut().push('x');
            }
            for link in finder.links(&scan) {
                let end = link.end().min(word.len());
                if word[end..].starts_with(['%', '\\', '@', '_', '~'])
                    || word[end..]
                        .strip_prefix(':')
                        .is_some_and(|tail| !tail.is_empty())
                {
                    continue;
                }
                if let Some(url) = destination(&word[link.start()..end]) {
                    links.push((start + link.start()..start + end, url.into()));
                }
                if links.len() == MAX_LINKS {
                    return links;
                }
            }
        }
        start += part.len();
    }
    links
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(not(target_os = "watchos"))]
    fn video_embeds_are_canonical_and_never_forward_tracking_queries() {
        let text = "看这个：https://www.bilibili.com/video/BV1Y3mfzdEeC/?spm_id_from=sample&vd_source=private&autoplay=1。";
        let (span, url) = find(text).pop().unwrap();
        let video = bilibili(&url, &text[span]).unwrap();
        assert_eq!(
            video.src,
            "https://player.bilibili.com/player.html?isOutside=true&bvid=BV1Y3mfzdEeC&autoplay=0"
        );
        assert_eq!(video.label, "哔哩哔哩 · BV1Y3mfzdEeC");
        let multi = bilibili(
            "http://m.bilibili.com/video/BV1Y3mfzdEeC?p=4&url=other",
            "第四集",
        )
        .unwrap();
        assert_eq!(multi.label, "第四集");
        assert_eq!(multi.src, format!("{}&page=4", video.src));
        for bad in [
            "https://www.bilibili.com.evil.example/video/BV1Y3mfzdEeC",
            "https://www.bilibili.com@evil.example/video/BV1Y3mfzdEeC",
            "javascript://www.bilibili.com/video/BV1Y3mfzdEeC",
            "https://www.bilibili.com:8443/video/BV1Y3mfzdEeC",
            "https://www.bilibili.com/video/BV1Y3mfzdEeC/download",
            "https://www.bilibili.com/video/BV1Y3mfzdEe%43",
            "https://www.bilibili.com/video/BV1Y3mfzdEeC//",
            "https://www.bilibili.com/video/BV1",
            "https://b23.tv/unknown",
        ] {
            assert!(bilibili(bad, "").is_none());
        }
    }

    #[test]
    fn links_detach_from_prose_without_damaging_the_target() {
        let text = "看（HTTPS://例子.测试/中文?a=1&b=2），进服：steam://connect/host:27015。再试 tg://resolve?domain=rble、my.app+v2://open/42!\n(http://[::1]:8080/wiki/Rble_(app)).";
        let links = find(text);
        let labels: Vec<_> = links
            .iter()
            .map(|(range, _)| &text[range.clone()])
            .collect();
        assert_eq!(
            labels,
            [
                "HTTPS://例子.测试/中文?a=1&b=2",
                "steam://connect/host:27015",
                "tg://resolve?domain=rble",
                "my.app+v2://open/42",
                "http://[::1]:8080/wiki/Rble_(app)"
            ]
        );
        assert!(links[0].1.starts_with("https://xn--"));
        assert!(
            links
                .iter()
                .all(|(_, target)| destination(target).is_some())
        );
    }

    #[test]
    fn fragments_launchers_and_empty_app_authority() {
        let text = "官网https://rble.example#install，weixin:// 另一端：rble:///channel/3";
        let found = find(text);
        let visible: Vec<_> = found.iter().map(|(r, _)| &text[r.clone()]).collect();
        assert_eq!(
            visible,
            [
                "https://rble.example#install",
                "weixin://",
                "rble:///channel/3"
            ]
        );
        assert_eq!(found[0].1, "https://rble.example/#install");
    }

    #[test]
    fn no_paths_scripts_credentials_or_control_characters() {
        for bad in [
            "example.org",
            "https://",
            "https:///host",
            "file:///tmp/note",
            "C://local/path",
            "SHELL://startup",
            "JavaScript://evil",
            "data://test",
            "intent://open",
            "ms-settings://privacy",
            "content://private",
            "smb://host/doc",
            "http://@site",
            "https://user:password@host",
            "demo://foo\\bar",
            "demo://bad%0Aparam",
            "demo://bad\u{202e}name",
            "demo://host with spaces",
            "https://host:99999",
        ] {
            assert!(destination(bad).is_none(), "{bad}");
        }
        for bad in [
            "file:///private",
            "JavaScript://evil",
            "https://name@host",
            "demo://a%0d",
            "https://host:99999",
            "https://user:password@host",
            "demo://foo\\bar",
        ] {
            assert_eq!(find(bad), vec![], "{bad}");
        }
        assert!(find(&format!("test://open/{}", "a".repeat(MAX_URL))).is_empty());
        assert_eq!(find(&"rble://join/1 ".repeat(100)).len(), MAX_LINKS);
    }
}
