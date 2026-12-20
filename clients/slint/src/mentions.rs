//! The OS sees an opaque, short-lived handle. Channel IDs and message
//! contents remain in the current account's bounded in-memory inbox.
#[cfg(any(windows, target_os = "macos"))]
extern "C" fn activate(key: u64) {
    let _ = slint::invoke_from_event_loop(move || {
        crate::controller::with_app(|app| app.open_mention(key))
    });
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn rble_mentions_start(open: extern "C" fn(u64));
    fn rble_mentions_post(key: u64, silent: bool);
    fn rble_mentions_clear();
}

pub fn start() {
    #[cfg(target_os = "macos")]
    // SAFETY: the function pointer is static and forwards to the event loop.
    unsafe {
        rble_mentions_start(activate)
    }
}

pub fn post(key: u64, silent: bool) {
    #[cfg(target_os = "macos")]
    // SAFETY: only values are copied.
    unsafe {
        rble_mentions_post(key, silent)
    }
    #[cfg(windows)]
    {
        let _ = win::show(key, silent);
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = (key, silent);
}

pub fn clear() {
    #[cfg(target_os = "macos")]
    // SAFETY: UI thread only, no data crosses this boundary.
    unsafe {
        rble_mentions_clear()
    }
    #[cfg(windows)]
    win::clear();
}

#[cfg(windows)]
pub use win::notifications;

#[cfg(windows)]
mod win {
    use windows::{
        Data::Xml::Dom::XmlDocument,
        Foundation::TypedEventHandler,
        UI::Notifications::{ToastNotification, ToastNotificationManager},
        Win32::System::WinRT::{RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize},
        core::{HSTRING, Result, h},
    };

    const APP_ID: &HSTRING = h!("Rble.Desktop");

    pub fn notifications() -> impl Drop {
        struct Apartment(bool);
        impl Drop for Apartment {
            fn drop(&mut self) {
                if self.0 {
                    // SAFETY: balanced with this thread's successful initialization.
                    unsafe { RoUninitialize() }
                }
            }
        }
        // SAFETY: on the main STA, before opening any windows. Failed
        // notification setup must not prevent the app from launching.
        unsafe {
            let _ = windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(
                APP_ID.as_ptr(),
            );
            Apartment(RoInitialize(RO_INIT_SINGLETHREADED).is_ok())
        }
    }

    pub fn show(key: u64, silent: bool) -> Result<()> {
        let document = XmlDocument::new()?;
        let sound = if silent {
            r#"<audio silent="true"/>"#
        } else {
            ""
        };
        document.LoadXml(&HSTRING::from(format!(
            r#"<toast><visual><binding template="ToastGeneric"><text>Rble</text><text>有人在会话中提到了你</text></binding></visual>{sound}</toast>"#)))?;
        let toast = ToastNotification::CreateToastNotification(&document)?;
        toast.SetTag(&HSTRING::from(format!("{key:x}")))?;
        toast.SetExpiresOnReboot(true)?;
        toast.Activated(&TypedEventHandler::new(move |_, _| {
            super::activate(key);
            Ok(())
        }))?;
        ToastNotificationManager::CreateToastNotifierWithId(APP_ID)?.Show(&toast)
    }
    pub fn clear() {
        if let Ok(history) = ToastNotificationManager::History() {
            let _ = history.ClearWithId(APP_ID);
        }
    }
}
