use crate::controller::with_app;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};

pub const CHOICES: [&str; 7] = ["F8", "F6", "F7", "F9", "F10", "Ctrl+Space", "Alt+V"];

#[derive(Default)]
pub struct Shortcut {
    manager: Option<GlobalHotKeyManager>,
    current: Option<HotKey>,
}
impl Shortcut {
    pub fn listen() {
        GlobalHotKeyEvent::set_event_handler(Some(|event: GlobalHotKeyEvent| {
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|app| {
                    app.global_key(event.id, event.state == HotKeyState::Pressed);
                })
            });
        }));
    }
    pub fn matches(&self, id: u32) -> bool {
        self.current.is_some_and(|v| v.id() == id)
    }
    pub fn set(&mut self, index: Option<i32>) -> bool {
        let next = index
            .and_then(|i| CHOICES.get(i as usize))
            .and_then(|s| s.parse::<HotKey>().ok());
        if self.current == next {
            return next.is_some();
        }
        if let (Some(manager), Some(old)) = (&self.manager, self.current.take()) {
            let _ = manager.unregister(old);
        }
        let Some(key) = next else { return false };
        if self.manager.is_none() {
            self.manager = GlobalHotKeyManager::new().ok();
        }
        if self
            .manager
            .as_ref()
            .is_some_and(|m| m.register(key).is_ok())
        {
            self.current = Some(key);
            return true;
        }
        false
    }
}
impl Drop for Shortcut {
    fn drop(&mut self) {
        self.set(None);
    }
}

#[derive(Clone, Copy)]
pub enum MicRequest {
    Voice(i64),
    Test(u32),
}

#[cfg(target_os = "macos")]
pub fn authorize_mic(request: MicRequest) -> Option<bool> {
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
    // SAFETY: AVFoundation's audio media type is static. AVFoundation copies
    // the completion block, which captures only an integer, never a UI handle.
    unsafe {
        let Some(media) = AVMediaTypeAudio else {
            return Some(false);
        };
        match AVCaptureDevice::authorizationStatusForMediaType(media) {
            AVAuthorizationStatus::Authorized => Some(true),
            AVAuthorizationStatus::NotDetermined => {
                let handler = RcBlock::new(move |allowed: Bool| {
                    let granted = allowed.as_bool();
                    let _ = slint::invoke_from_event_loop(move || {
                        with_app(|app| app.permission(request, granted))
                    });
                });
                AVCaptureDevice::requestAccessForMediaType_completionHandler(media, &handler);
                None
            }
            _ => Some(false),
        }
    }
}
#[cfg(not(target_os = "macos"))]
pub fn authorize_mic(_request: MicRequest) -> Option<bool> {
    Some(true)
}

pub fn open_browser(target: &str) -> bool {
    let href = match target {
        "author" => "https://github.com/isTrih",
        "repository" => "https://github.com/isTrih/rble",
        _ => target,
    };
    if href.len() > 1024 || href.contains(['\\', '\r', '\n']) {
        return false;
    }
    let Ok(url) = url::Url::parse(href) else {
        return false;
    };
    matches!(url.scheme(), "http" | "https")
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && webbrowser::open(url.as_str()).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shortcuts_are_distinct_and_valid() {
        let ids: std::collections::BTreeSet<_> = CHOICES
            .map(|s| s.parse::<HotKey>().unwrap().id())
            .into_iter()
            .collect();
        assert_eq!(ids.len(), CHOICES.len());
    }
    #[test]
    fn never_launch_untrusted_schemes() {
        for bad in [
            "file:///example",
            "javascript:void(0)",
            "https://user@example.org",
            "data:text/plain,value",
        ] {
            assert!(!open_browser(bad))
        }
    }
}
