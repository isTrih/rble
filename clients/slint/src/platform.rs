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

pub fn web_target(target: &str) -> Option<String> {
    rble_desktop::links::destination(target)
        .filter(|url| matches!(url.scheme(), "https" | "http"))
        .map(Into::into)
}

pub fn open_link(target: &str) -> bool {
    let href = match target {
        "author" => "https://github.com/isTrih",
        "repository" => "https://github.com/isTrih/rble",
        _ => target,
    };
    let Some(url) = rble_desktop::links::destination(href) else {
        return false;
    };
    if matches!(url.scheme(), "http" | "https") {
        return webbrowser::open(url.as_str()).is_ok();
    }
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::NSWorkspace;
        use objc2_foundation::{NSString, NSURL};
        NSURL::URLWithString(&NSString::from_str(url.as_str()))
            .is_some_and(|target| NSWorkspace::sharedWorkspace().openURL(&target))
    }
    #[cfg(windows)]
    {
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
        let target: Vec<_> = url.as_str().encode_utf16().chain([0]).collect();
        // SAFETY: pass a validated, NUL-terminated URL as a single target.
        // Never concatenate a command line or supply executable arguments.
        let result = unsafe {
            ShellExecuteW(
                null_mut(),
                windows_sys::w!("open"),
                target.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            )
        };
        result as isize > 32
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    false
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
            assert!(!open_link(bad))
        }
        assert!(web_target("steam://connect/server").is_none());
        assert_eq!(
            web_target("HTTPS://rble.example").as_deref(),
            Some("https://rble.example/")
        );
    }
}
