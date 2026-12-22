#[cfg(any(windows, target_os = "macos"))]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::winit::window::Window;

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn rble_voice_panel(view: *mut std::ffi::c_void);
    fn rble_desktop_visible(visible: bool);
}

pub(crate) fn desktop_visible(visible: bool) {
    #[cfg(target_os = "macos")]
    // SAFETY: calls originate from the Slint event loop on the AppKit thread.
    unsafe {
        rble_desktop_visible(visible)
    }
    #[cfg(not(target_os = "macos"))]
    let _ = visible;
}

pub(super) fn panel(w: &Window) {
    use slint::winit_030::winit::window::WindowLevel;
    w.set_resizable(false);
    w.set_window_level(WindowLevel::AlwaysOnTop);
    #[cfg(target_os = "macos")]
    if let Ok(handle) = w.window_handle()
        && let RawWindowHandle::AppKit(view) = handle.as_raw()
    {
        // SAFETY: AppKit only borrows this live view for this synchronous call.
        unsafe { rble_voice_panel(view.ns_view.as_ptr()) }
    }
    #[cfg(windows)]
    {
        use slint::winit_030::winit::platform::windows::WindowExtWindows;
        w.set_skip_taskbar(true);
    }
}

#[cfg(windows)]
pub(super) fn alpha(w: &Window, opacity: u8) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongW, LWA_ALPHA, SetLayeredWindowAttributes, SetWindowLongW,
        WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
    };
    let Ok(handle) = w.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(native) = handle.as_raw() else {
        return;
    };
    let hwnd = native.hwnd.get() as _;
    // The standard DX12 HWND surface advertises opaque compositing only.
    // Apply alpha to the panel in DWM so an inactive panel never darkens
    // against a black swapchain. Keep the main window's style untouched.
    // SAFETY: only the current, live panel is modified on the UI thread.
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let target = (style | WS_EX_TOOLWINDOW | WS_EX_LAYERED) & !WS_EX_APPWINDOW;
        if style != target {
            SetWindowLongW(hwnd, GWL_EXSTYLE, target as i32);
        }
        SetLayeredWindowAttributes(hwnd, 0, opacity, LWA_ALPHA);
    }
}

// Windows uses ICON_SMALL in the thumbnail strip and ICON_BIG for the
// taskbar and Alt+Tab. Winit owns the two HICON lifetimes for this HWND.
#[cfg(windows)]
use slint::winit_030::winit::window::Icon;
#[cfg(windows)]
thread_local! { static BRAND: std::cell::RefCell<Option<Icon>> = const { std::cell::RefCell::new(None) }; }

#[cfg(windows)]
pub(super) fn set_brand(image: Option<&slint::Image>) {
    let icon = image
        .and_then(slint::Image::to_rgba8)
        .and_then(|b| Icon::from_rgba(b.as_bytes().to_vec(), b.width(), b.height()).ok());
    BRAND.set(icon);
}

#[cfg(windows)]
pub(super) fn icons(w: &Window) {
    use slint::winit_030::winit::{
        dpi::PhysicalSize,
        platform::windows::{IconExtWindows, WindowExtWindows},
    };
    let resource = |logical: f64| {
        let side = (logical * w.scale_factor()).round() as u32;
        Icon::from_resource(1, Some(PhysicalSize::new(side, side))).ok()
    };
    BRAND.with_borrow(|brand| {
        if let Some(small) = brand.clone().or_else(|| resource(16.)) {
            w.set_window_icon(Some(small));
        }
        if let Some(large) = brand.clone().or_else(|| resource(32.)) {
            w.set_taskbar_icon(Some(large));
        }
    });
}

#[cfg(windows)]
pub(super) fn shape(w: &Window) {
    use windows_sys::Win32::Graphics::{
        Dwm::{
            DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND, DwmSetWindowAttribute,
        },
        Gdi::{CreateRoundRectRgn, DeleteObject, SetWindowRgn},
    };
    let Ok(handle) = w.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(native) = handle.as_raw() else {
        return;
    };
    let hwnd = native.hwnd.get() as _;
    let size = w.inner_size();
    if size.width == 0 || size.height == 0 || w.is_minimized() == Some(true) {
        return;
    }
    // A binary HRGN opts a window out of DWM's antialiased corners.
    // Try the native mask before assigning any region. The voice tool uses
    // window-wide opacity, never per-pixel alpha on Windows.
    let preference = if w.is_maximized() {
        DWMWCP_DONOTROUND
    } else {
        DWMWCP_ROUND
    };
    // SAFETY: the current HWND and enum are live for this synchronous call.
    let status = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            std::ptr::from_ref(&preference).cast(),
            std::mem::size_of_val(&preference) as u32,
        )
    };
    if status >= 0 {
        return;
    }
    // Win10 has no corner preference. Match the smaller painted radius at
    // the actual monitor scale to minimize steps along the fallback cutout.
    let diameter = (w.scale_factor() * 16.).round() as i32;
    // SAFETY: a successful SetWindowRgn transfers ownership to Windows.
    // No handle survives this call. Maximized windows fill the work area.
    unsafe {
        if w.is_maximized() {
            SetWindowRgn(hwnd, std::ptr::null_mut(), 1);
        } else {
            let region = CreateRoundRectRgn(
                0,
                0,
                size.width as i32 + 1,
                size.height as i32 + 1,
                diameter,
                diameter,
            );
            if !region.is_null() && SetWindowRgn(hwnd, region, 1) == 0 {
                DeleteObject(region);
            }
        }
    }
}
