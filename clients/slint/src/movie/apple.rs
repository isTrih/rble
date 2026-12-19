use std::{
    ffi::{CString, c_char, c_void},
    path::Path,
    ptr::NonNull,
};
unsafe extern "C" {
    fn rble_movie_open(parent: *mut c_void, file: *const c_char, muted: bool) -> *mut c_void;
    fn rble_movie_toggle(view: *mut c_void);
    fn rble_movie_mute(view: *mut c_void, muted: bool);
    fn rble_movie_visible(view: *mut c_void, shown: bool);
    fn rble_movie_close(view: *mut c_void);
}

// The retained NSView has exactly one owner, confined to Slint's UI thread.
pub struct Movie(NonNull<c_void>);
impl Movie {
    pub fn open(window: &slint::Window, path: &Path, muted: bool) -> Option<Self> {
        let raw_window_handle::RawWindowHandle::AppKit(handle) = super::parent(window)? else {
            return None;
        };
        let name = CString::new(path.to_str()?).ok()?;
        // SAFETY: parent belongs to the visible Slint window. AVFoundation
        // takes its own URL copy before the temporary CString is dropped.
        NonNull::new(unsafe { rble_movie_open(handle.ns_view.as_ptr(), name.as_ptr(), muted) })
            .map(Self)
    }
    pub fn resize(&self, _: &slint::Window) {} // AppKit autoresizing mask
    pub fn mute(&self, mute: bool) {
        unsafe { rble_movie_mute(self.0.as_ptr(), mute) }
    }
    pub fn toggle(&self) {
        unsafe { rble_movie_toggle(self.0.as_ptr()) }
    }
    pub fn visible(&self, shown: bool) {
        unsafe { rble_movie_visible(self.0.as_ptr(), shown) }
    }
}
impl Drop for Movie {
    fn drop(&mut self) {
        unsafe { rble_movie_close(self.0.as_ptr()) }
    }
}
