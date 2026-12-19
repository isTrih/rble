use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
use std::{ffi::c_void, path::Path, sync::OnceLock};
use windows::{
    Win32::{
        Foundation::HWND,
        Media::MediaFoundation::{
            IMFPMediaPlayer, MFP_CREATION_OPTIONS, MFP_MEDIAPLAYER_STATE_PLAYING,
            MFP_OPTION_NO_MMCSS,
        },
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        UI::WindowsAndMessaging::*,
    },
    core::{BOOL, HRESULT, HSTRING, Interface, PCWSTR, w},
};

// Media Foundation is an optional OS component on Windows N and Server.
// Resolve it only on first playback so its absence never prevents voice/login.
fn create_player(url: &str, child: HWND) -> Option<IMFPMediaPlayer> {
    type Create = unsafe extern "system" fn(
        PCWSTR,
        BOOL,
        MFP_CREATION_OPTIONS,
        *mut c_void,
        HWND,
        *mut *mut c_void,
    ) -> HRESULT;
    static MEDIA: OnceLock<Option<Library>> = OnceLock::new();
    // SAFETY: restrict resolution to System32. The ABI matches mfplay.h and
    // windows-rs. Keep the module loaded for all COM objects and worker threads.
    unsafe {
        let module = MEDIA
            .get_or_init(|| {
                Library::load_with_flags("mfplay.dll", LOAD_LIBRARY_SEARCH_SYSTEM32).ok()
            })
            .as_ref()?;
        let create = module.get::<Create>(b"MFPCreateMediaPlayer\0").ok()?;
        let url = HSTRING::from(url);
        let mut result = std::ptr::null_mut();
        create(
            PCWSTR(url.as_ptr()),
            false.into(),
            MFP_OPTION_NO_MMCSS,
            std::ptr::null_mut(),
            child,
            &mut result,
        )
        .ok()
        .ok()?;
        (!result.is_null()).then(|| IMFPMediaPlayer::from_raw(result))
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // Every S_OK or S_FALSE initialization needs its own matching release.
        unsafe { CoUninitialize() }
    }
}
struct Surface(HWND);
impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: the child window was created on this same UI thread.
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

pub struct Movie {
    player: IMFPMediaPlayer,
    child: Surface,
    _com: Apartment,
}

fn frame(window: &slint::Window) -> (i32, i32, i32) {
    let inset = (58.0 * window.scale_factor()).round() as i32;
    let size = window.size();
    (
        inset,
        size.width as i32,
        (size.height as i32 - 2 * inset).max(1),
    )
}
impl Movie {
    pub fn open(window: &slint::Window, path: &Path, muted: bool) -> Option<Self> {
        let raw_window_handle::RawWindowHandle::Win32(handle) = super::parent(window)? else {
            return None;
        };
        let url = url::Url::from_file_path(path).ok()?;
        let (inset, width, height) = frame(window);
        // SAFETY: winit owns the parent throughout this scope. Both RAII
        // guards clean up on failures. No callbacks or raw pointers escape.
        unsafe {
            let status = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            status.ok().ok()?;
            let com = Apartment;
            let child = Surface(
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("STATIC"),
                    w!(""),
                    WS_VISIBLE | WS_CHILD | WS_CLIPSIBLINGS,
                    0,
                    inset,
                    width,
                    height,
                    Some(HWND(handle.hwnd.get() as *mut c_void)),
                    None,
                    None,
                    None,
                )
                .ok()?,
            );
            let movie = Self {
                player: create_player(url.as_str(), child.0)?,
                child,
                _com: com,
            };
            if muted {
                movie.player.SetMute(true).ok()?;
            }
            movie.player.Play().ok()?;
            Some(movie)
        }
    }
    pub fn mute(&self, muted: bool) {
        unsafe {
            if self.player.SetMute(muted).is_err() && muted {
                let _ = self.player.Pause();
            }
        }
    }
    pub fn visible(&self, shown: bool) {
        unsafe {
            if !shown {
                let _ = self.player.Pause();
            }
            let _ = ShowWindow(self.child.0, if shown { SW_SHOWNA } else { SW_HIDE });
            if shown {
                let _ = self.player.UpdateVideo();
            }
        }
    }
    pub fn resize(&self, window: &slint::Window) {
        let (inset, width, height) = frame(window);
        unsafe {
            let _ = MoveWindow(self.child.0, 0, inset, width, height, true);
            let _ = self.player.UpdateVideo();
        }
    }
    pub fn toggle(&self) {
        unsafe {
            if self.player.GetState() == Ok(MFP_MEDIAPLAYER_STATE_PLAYING) {
                let _ = self.player.Pause();
            } else {
                let _ = self.player.Play();
            }
        }
    }
}
impl Drop for Movie {
    fn drop(&mut self) {
        // Shutdown detaches the renderer before Surface destroys its HWND.
        unsafe {
            let _ = self.player.Shutdown();
        }
    }
}
