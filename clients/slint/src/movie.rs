//! System decoders render only a verified local attachment in a child of
//! Rble's main window. The controller drops the player before hiding that window.
#[cfg(target_os = "macos")]
mod apple;
#[cfg(windows)]
mod win;

#[cfg(target_os = "macos")]
pub use apple::Movie;
#[cfg(windows)]
pub use win::Movie;

#[cfg(any(windows, target_os = "macos"))]
fn parent(window: &slint::Window) -> Option<raw_window_handle::RawWindowHandle> {
    use raw_window_handle::HasWindowHandle;
    use slint::winit_030::WinitWindowAccessor;
    window
        .with_winit_window(|w| w.window_handle().ok().map(|h| h.as_raw()))
        .flatten()
}

#[cfg(not(any(windows, target_os = "macos")))]
pub struct Movie;
#[cfg(not(any(windows, target_os = "macos")))]
impl Movie {
    pub fn open(_: &slint::Window, _: &std::path::Path, _: bool) -> Option<Self> {
        None
    }
    pub fn toggle(&self) {}
    pub fn resize(&self, _: &slint::Window) {}
    pub fn mute(&self, _: bool) {}
    pub fn visible(&self, _: bool) {}
}
