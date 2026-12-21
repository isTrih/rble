//! Native, viewport-bound children for official Bilibili embeds. Slint owns
//! the chat layout; no browser engine or player loop is started for text.
use crate::{MainWindow, State};
use slint::ComponentHandle;

#[cfg(not(any(windows, target_os = "macos")))]
pub fn install(_: &MainWindow) {}

#[cfg(any(windows, target_os = "macos"))]
pub use native::install;

#[cfg(any(windows, target_os = "macos"))]
mod native {
    use super::*;
    use slint::{Timer, TimerMode, winit_030::WinitWindowAccessor};
    use std::{
        cell::{Cell, RefCell},
        collections::{HashMap, HashSet},
        rc::Rc,
        time::Duration,
    };
    use wry::{
        WebView, WebViewBuilder,
        dpi::{LogicalPosition, LogicalSize},
    };

    #[derive(Copy, Clone, Debug, PartialEq, Eq)]
    struct Area {
        left: i32,
        top: i32,
        width: u32,
        visible: u32,
        height: u32,
        cut: i32,
    }
    impl Area {
        fn clipped(x: f32, y: f32, w: f32, h: f32, start: f32, end: f32) -> Option<Self> {
            if ![x, y, w, h, start, end].iter().all(|v| v.is_finite()) || x < 0. || w < 1. || h < 1.
            {
                return None;
            }
            let top = y.max(start).ceil();
            let bottom = (y + h).min(end).floor();
            (bottom > top && top >= 0.).then(|| Self {
                left: x.round() as i32,
                top: top as i32,
                width: w.round() as u32,
                visible: (bottom - top) as u32,
                height: h.round() as u32,
                cut: (top - y).round() as i32,
            })
        }
        fn bounds(self) -> wry::Rect {
            wry::Rect {
                position: LogicalPosition::new(self.left, self.top - self.cut).into(),
                size: LogicalSize::new(self.width, self.height).into(),
            }
        }
    }

    // Only accept the canonical player constructed by the local Rust core.
    // Both user-generated HTML and arbitrary destinations are untrusted.
    fn accepted(src: &str) -> bool {
        let Some(tail) =
            src.strip_prefix("https://player.bilibili.com/player.html?isOutside=true&bvid=")
        else {
            return false;
        };
        let Some((bv, page)) = tail.split_once("&autoplay=0") else {
            return false;
        };
        bv.len() == 12
            && bv.starts_with("BV1")
            && bv.bytes().all(|b| b.is_ascii_alphanumeric())
            && (page.is_empty()
                || page.strip_prefix("&page=").is_some_and(|s| {
                    s.len() <= 5
                        && s.bytes().all(|b| b.is_ascii_digit())
                        && s.parse::<u16>().is_ok_and(|n| n > 1)
                }))
    }

    // WebKit's desktop player can remain at 00:00 while the official
    // lightweight player has already rendered a poster and touch controls.
    // Navigate the child itself. Opaque HTML parents suppress the official
    // mobile redirect and can reject storage or the entire embed.
    fn player_url(src: &str) -> Option<String> {
        if !accepted(src) {
            return None;
        }
        if cfg!(target_os = "macos") {
            let query = src.split_once('?')?.1.replace("&page=", "&p=");
            Some(format!(
                "https://www.bilibili.com/blackboard/webplayer/mbplayer.html?{query}"
            ))
        } else {
            Some(src.to_owned())
        }
    }

    struct Frame {
        view: WebView,
        area: Area,
        check: Timer,
        hidden: bool,
        #[cfg(feature = "preview")]
        serial: u64,
    }
    impl Frame {
        fn create(app: &MainWindow, src: &str, area: Area) -> Option<Self> {
            let allowed = player_url(src)?;
            let view = app.window().with_winit_window(|parent| {
                WebViewBuilder::new()
                    .with_url(allowed.clone())
                    .with_bounds(area.bounds())
                    .with_visible(false)
                    .with_background_color((28, 31, 42, 255))
                    .with_focused(false)
                    .with_devtools(false)
                    .with_incognito(true)
                    .with_clipboard(false)
                    .with_autoplay(false)
                    .with_hotkeys_zoom(false)
                    .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
                    .with_navigation_handler(move |url| url == allowed)
                    .with_download_started_handler(|_, _| false)
                    .with_permission_handler(|_| wry::PermissionResponse::Deny)
                    .build_as_child(parent)
                    .ok()
            })??;
            let frame = Self {
                view,
                area,
                check: Timer::default(),
                hidden: false,
                #[cfg(feature = "preview")]
                serial: {
                    static CREATED: std::sync::atomic::AtomicU64 =
                        std::sync::atomic::AtomicU64::new(0);
                    CREATED.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                },
            };
            frame.place(area)?;
            frame.view.set_visible(true).ok()?;
            Some(frame)
        }
        #[cfg(target_os = "macos")]
        fn place(&self, a: Area) -> Option<()> {
            use wry::WebViewExtMacOS;
            unsafe extern "C" {
                fn rble_place_player(
                    view: *const std::ffi::c_void,
                    left: i32,
                    top: i32,
                    width: i32,
                    height: i32,
                    cut: i32,
                    visible: i32,
                );
            }
            let view = self.view.webview();
            // SAFETY: the retained native view stays alive for this synchronous UI call.
            unsafe {
                rble_place_player(
                    objc2::rc::Retained::as_ptr(&view).cast(),
                    a.left,
                    a.top,
                    a.width as i32,
                    a.height as i32,
                    a.cut,
                    a.visible as i32,
                );
            }
            Some(())
        }
        #[cfg(windows)]
        fn place(&self, a: Area) -> Option<()> {
            use windows_sys::Win32::{
                Graphics::Gdi::{
                    CreateRectRgn, DeleteObject, RDW_ALLCHILDREN, RDW_INVALIDATE, RDW_NOERASE,
                    RedrawWindow, SetWindowRgn,
                },
                UI::{
                    HiDpi::GetDpiForWindow,
                    WindowsAndMessaging::{
                        SWP_NOACTIVATE, SWP_NOCOPYBITS, SWP_NOREDRAW, SWP_NOZORDER, SetWindowPos,
                    },
                },
            };
            use wry::WebViewExtWindows;
            // Wry normally resizes the WebView2 controller and asynchronously
            // moves the child. Keep the page size stable during scroll and
            // publish the new region and position together, without erasing.
            let hwnd = self.view.hwnd().0;
            // SAFETY: Wry owns this child on the UI thread. Windows owns a
            // successfully installed region. We delete it only on failure.
            unsafe {
                let dpi = GetDpiForWindow(hwnd);
                if dpi == 0 {
                    return None;
                }
                let px = |v: i32| (f64::from(v) * f64::from(dpi) / 96.).round() as i32;
                let (w, h) = (px(a.width as i32), px(a.height as i32));
                let controller = self.view.controller();
                let mut bounds = windows::Win32::Foundation::RECT::default();
                controller.Bounds(&mut bounds).ok()?;
                if bounds.right != w || bounds.bottom != h {
                    controller
                        .SetBounds(windows::Win32::Foundation::RECT {
                            left: 0,
                            top: 0,
                            right: w,
                            bottom: h,
                        })
                        .ok()?;
                }
                let region = CreateRectRgn(0, px(a.cut), w, px(a.cut + a.visible as i32).min(h));
                if region.is_null() {
                    return None;
                }
                if SetWindowRgn(hwnd, region, 0) == 0 {
                    DeleteObject(region);
                    return None;
                }
                if SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    px(a.left),
                    px(a.top - a.cut),
                    w,
                    h,
                    SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOCOPYBITS | SWP_NOREDRAW,
                ) == 0
                {
                    return None;
                }
                RedrawWindow(
                    hwnd,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_NOERASE,
                );
            }
            Some(())
        }
        fn position(&mut self, area: Area) {
            if self.area == area && !self.hidden {
                return;
            }
            if self.place(area).is_none() {
                self.conceal();
                return;
            }
            self.area = area;
            if self.hidden && self.view.set_visible(true).is_ok() {
                self.hidden = false;
            }
        }
        fn conceal(&mut self) {
            if self.hidden {
                return;
            }
            self.hidden = true;
            let _ = self
                .view
                .evaluate_script("document.querySelectorAll('video,audio').forEach(v=>v.pause())");
            let _ = self.view.set_visible(false);
            #[cfg(target_os = "macos")]
            {
                use wry::WebViewExtMacOS;
                unsafe extern "C" {
                    fn rble_hide_player(view: *const std::ffi::c_void);
                }
                let view = self.view.webview();
                // SAFETY: retained view, synchronous call on the UI thread.
                unsafe {
                    rble_hide_player(objc2::rc::Retained::as_ptr(&view).cast());
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    impl Drop for Frame {
        fn drop(&mut self) {
            use wry::WebViewExtMacOS;
            unsafe extern "C" {
                fn rble_remove_player(view: *const std::ffi::c_void);
            }
            let view = self.view.webview();
            // SAFETY: release our clipping parent before the child drops.
            unsafe {
                rble_remove_player(objc2::rc::Retained::as_ptr(&view).cast());
            }
        }
    }

    type Key = (slint::SharedString, slint::SharedString);
    #[derive(Default)]
    struct Host {
        queued: Cell<bool>,
        generation: Cell<u64>,
        requested: RefCell<HashMap<Key, Area>>,
        active: RefCell<HashMap<Key, Option<Frame>>>,
        missing: RefCell<HashSet<Key>>,
        dirty: Cell<bool>,
        measure: Timer,
        commit: Timer,
        retire: Timer,
    }

    impl Host {
        fn clear(&self) {
            self.generation.set(self.generation.get().wrapping_add(1));
            self.queued.set(false);
            self.dirty.set(false);
            self.missing.borrow_mut().clear();
            self.measure.stop();
            self.commit.stop();
            self.retire.stop();
            self.requested.borrow_mut().clear();
            self.active.borrow_mut().clear();
        }
        fn layout(self: &Rc<Self>, app: &MainWindow) {
            if !app.window().is_visible() || !app.global::<State>().get_players_enabled() {
                self.clear();
                return;
            }
            let wanted = self.requested.take();
            let generation = self.generation.get();
            // Hide immediately. A short, bounded grace period preserves the
            // same child across virtual-row recycling and direction changes.
            let mut missing = HashSet::new();
            for (key, frame) in self.active.borrow_mut().iter_mut() {
                if !wanted.contains_key(key) {
                    if let Some(frame) = frame {
                        frame.conceal();
                    }
                    missing.insert(key.clone());
                }
            }
            if !missing.is_empty() && !self.retire.running() {
                let weak = Rc::downgrade(self);
                self.retire.start(
                    TimerMode::SingleShot,
                    Duration::from_millis(260),
                    move || {
                        if let Some(host) = weak.upgrade() {
                            let expired = host.missing.take();
                            host.active
                                .borrow_mut()
                                .retain(|key, _| !expired.contains(key));
                        }
                    },
                );
            }
            self.missing.replace(missing);
            for (key, area) in wanted {
                // Creating a native WebView2 controller can pump window messages.
                // Do not hold a RefCell borrow or a Slint controller across it.
                if let Some(frame) = self.active.borrow_mut().get_mut(&key) {
                    if let Some(frame) = frame {
                        frame.position(area);
                    }
                    continue;
                }
                let frame = Frame::create(app, &key.1, area);
                if self.generation.get() != generation {
                    return;
                }
                if let Some(created) = &frame {
                    self.verify(app, key.clone(), created);
                }
                self.active.borrow_mut().insert(key, frame);
            }
            app.global::<State>().set_player_unavailable(
                self.active
                    .borrow()
                    .iter()
                    .any(|(key, value)| value.is_none() && !self.missing.borrow().contains(key)),
            );
            self.queued.set(false);
            if self.dirty.replace(false) {
                app.global::<State>().invoke_arrange_players();
            }
        }

        // One bounded check after navigation. No idle tick, page bridge,
        // access to messages, or offscreen player activity.
        fn verify(self: &Rc<Self>, app: &MainWindow, key: Key, frame: &Frame) {
            use std::sync::{
                Arc,
                atomic::{AtomicBool, Ordering},
            };
            let weak = Rc::downgrade(self);
            let window = app.as_weak();
            frame
                .check
                .start(TimerMode::SingleShot, Duration::from_secs(15), move || {
                    let Some(host) = weak.upgrade() else { return };
                    let ok = Arc::new(AtomicBool::new(false));
                    let reply = ok.clone();
                    let active = host.active.borrow();
                    let Some(Some(frame)) = active.get(&key) else {
                        return;
                    };
                    let _ = frame.view.evaluate_script_with_callback(
                        // A desktop shell with 00:00 / 00:00 can still have
                        // both a video element and a player object.
                        r"(() => {
                            const v = document.querySelector('video');
                            return !!window.player && !!v && document.body.offsetHeight > 0 &&
                                (!v.paused || v.duration > 0 || /\b(?!00:00)\d{2,}:\d\d\b/.test(document.body.innerText));
                        })()",
                        move |value| {
                            reply.store(value == "true" || value == "1", Ordering::Relaxed)
                        },
                    );
                    let (key, weak, window) = (key.clone(), weak.clone(), window.clone());
                    // Store the deadline on this particular frame. Recycling
                    // its message cancels the stale result too.
                    frame
                        .check
                        .start(TimerMode::SingleShot, Duration::from_secs(3), move || {
                            if ok.load(Ordering::Relaxed) {
                                return;
                            }
                            if let (Some(host), Some(app)) = (weak.upgrade(), window.upgrade()) {
                                host.active.borrow_mut().insert(key.clone(), None);
                                app.global::<State>().set_player_unavailable(true);
                            }
                        });
                });
        }
    }

    // Only used with the synthetic message list. Check the native child,
    // which is not captured by Slint's GPU snapshots.
    #[cfg(feature = "preview")]
    fn probe(window: slint::Weak<MainWindow>, host: Rc<Host>) {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let response = Arc::new(AtomicBool::new(false));
        let baseline = Rc::new(Cell::new(None));
        for i in 0..20 {
            let (window, host, baseline) = (window.clone(), host.clone(), baseline.clone());
            Timer::single_shot(Duration::from_millis(4100 + i * 60), move || {
                use slint::platform::WindowEvent;
                let app = window.unwrap();
                let (serial, area) = {
                    let active = host.active.borrow();
                    let frame = active
                        .values()
                        .next()
                        .and_then(Option::as_ref)
                        .expect("lost visible player");
                    (frame.serial, frame.area)
                };
                if let Some((first, top)) = baseline.get() {
                    assert_eq!(serial, first, "scroll recreated native player");
                    if i == 10 {
                        assert!(area.top > top + 5, "the row did not move");
                    }
                } else {
                    baseline.set(Some((serial, area.top)));
                }
                let position =
                    slint::LogicalPosition::new(area.left as f32 + 15., area.top as f32 - 14.);
                app.window().dispatch_event(WindowEvent::PointerScrolled {
                    position,
                    delta_x: 0.,
                    delta_y: if i < 10 { 8. } else { -8. },
                });
            });
        }
        Timer::single_shot(Duration::from_secs(9), move || {
            let app = window.unwrap();
            let ui = app.global::<State>();
            {
                let active = host.active.borrow();
                assert!(ui.get_players_enabled(), "visible player disabled");
                assert_eq!(active.len(), 1, "expected exactly one native player");
                let frame = active
                    .values()
                    .next()
                    .unwrap()
                    .as_ref()
                    .expect("native child");
                let area = frame.area;
                assert_eq!(baseline.get().unwrap().0, frame.serial);
                println!("PASS same native child through 20 scroll events");
                assert!(area.visible > 80 && area.width > 200);
                println!(
                    "Native player {} x {}, visible {}",
                    area.width, area.height, area.visible
                );
                let confirmed = response.clone();
                frame.view.evaluate_script_with_callback(
                    r#"(() => { const video=document.querySelector('video'); return !!window.player && !!video && video.paused && new URL(location.href).searchParams.get('bvid')==='BV1Y3mfzdEeC' && document.documentElement.clientWidth > 200 && document.documentElement.clientHeight > 80 })()"#,
                    move |v| { confirmed.store(v == "true" || v == "1",Ordering::Relaxed); }
                ).expect("read player layout");
                #[cfg(target_os = "macos")]
                {
                    use wry::WebViewExtMacOS;
                    unsafe extern "C" {
                        fn rble_frame_snapshot(view: *const std::ffi::c_void);
                    }
                    let view = frame.view.webview();
                    // SAFETY: the retained WKWebView belongs to this UI thread.
                    unsafe {
                        rble_frame_snapshot(objc2::rc::Retained::as_ptr(&view).cast());
                    }
                }
            }
            Timer::single_shot(Duration::from_secs(3), move || {
                assert!(
                    response.load(Ordering::Relaxed),
                    "official player not ready"
                );
                let app = window.unwrap();
                let ui = app.global::<State>();
                ui.set_viewer(true);
                Timer::single_shot(Duration::from_millis(300), move || {
                    assert!(host.active.borrow().is_empty(), "child survived preview");
                    let app = window.unwrap();
                    let ui = app.global::<State>();
                    ui.set_viewer(false);
                    Timer::single_shot(Duration::from_millis(900), move || {
                        assert_eq!(host.active.borrow().len(), 1, "player did not return");
                        let app = window.unwrap();
                        let ui = app.global::<State>();
                        ui.set_posts(Default::default());
                        ui.set_has_players(false);
                        Timer::single_shot(Duration::from_millis(250), move || {
                            assert!(
                                host.active.borrow().is_empty(),
                                "child survived channel change"
                            );
                            println!(
                                "PASS native inline player URL, bounds, modal suspension and channel cleanup"
                            );
                            let _ = slint::quit_event_loop();
                        });
                    });
                });
            });
        });
    }

    pub fn install(app: &MainWindow) {
        // The synthetic screenshot suite must not send sample links to a website.
        #[cfg(feature = "preview")]
        if std::env::var_os("RBLE_PREVIEW_DIR").is_some()
            && std::env::var_os("RBLE_PREVIEW_EMBED").is_none()
        {
            return;
        }
        let ui = app.global::<State>();
        let host = Rc::new(Host::default());
        #[cfg(feature = "preview")]
        if std::env::var_os("RBLE_PREVIEW_DIR").is_some()
            && std::env::var_os("RBLE_PREVIEW_EMBED").is_some()
        {
            probe(app.as_weak(), host.clone());
        }
        let frames = host.clone();
        ui.on_clear_players(move || frames.clear());
        let frames = host.clone();
        ui.on_retry_player(move |id, src| {
            frames.active.borrow_mut().remove(&(id, src));
        });
        let frames = host.clone();
        ui.on_player_frame(move |id, src, x, y, w, h, top, bottom| {
            if let Some(area) = Area::clipped(x, y, w, h, top, bottom) {
                let key = (id, src);
                frames.missing.borrow_mut().remove(&key);
                frames.requested.borrow_mut().insert(key, area);
            }
        });
        // Sample once after a layout change, then reconcile all visible rows
        // together. Virtual rows may be recycled without a destruction callback.
        let window = app.as_weak();
        ui.on_arrange_players(move || {
            if host.queued.replace(true) {
                host.dirty.set(true);
                return;
            }
            let window = window.clone();
            let shared = Rc::downgrade(&host);
            host.measure
                .start(TimerMode::SingleShot, Duration::ZERO, move || {
                    let (Some(host), Some(app)) = (shared.upgrade(), window.upgrade()) else {
                        return;
                    };
                    host.dirty.set(false);
                    let ui = app.global::<State>();
                    if !ui.get_players_enabled() {
                        host.clear();
                        return;
                    }
                    host.requested.borrow_mut().clear();
                    ui.set_player_sample(ui.get_player_sample().wrapping_add(1));
                    let shared = shared.clone();
                    let window = window.clone();
                    host.commit
                        .start(TimerMode::SingleShot, Duration::ZERO, move || {
                            if let (Some(host), Some(app)) = (shared.upgrade(), window.upgrade()) {
                                host.layout(&app);
                            }
                        });
                });
        });
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn player_clips_to_the_chat_area_without_rescaling_video() {
            let area = Area::clipped(140., 40., 320., 180., 100., 187.).unwrap();
            assert_eq!(
                (area.top, area.cut, area.visible, area.height),
                (100, 60, 87, 180)
            );
            assert!(Area::clipped(0., -100., 320., 180., 100., 400.).is_none());
            assert!(Area::clipped(0., 400., 320., 180., 100., 400.).is_none());
        }
        #[test]
        fn view_uses_an_exact_player_origin_and_parameters() {
            let url = rble_desktop::links::bilibili(
                "https://www.bilibili.com/video/BV1Y3mfzdEeC?p=2",
                "",
            )
            .unwrap()
            .src;
            assert!(accepted(&url));
            let target = player_url(&url).unwrap();
            if cfg!(target_os = "macos") {
                assert_eq!(
                    target,
                    "https://www.bilibili.com/blackboard/webplayer/mbplayer.html?isOutside=true&bvid=BV1Y3mfzdEeC&autoplay=0&p=2"
                );
            } else {
                assert_eq!(target, url);
            }
            assert!(!accepted(
                &url.replace("bilibili.com", "bilibili.com.example.org")
            ));
            for extra in ["#later", "&autoplay=1", "\" allow=\"microphone", "<script>"] {
                assert!(!accepted(&format!("{url}{extra}")));
            }
        }
    }
}
