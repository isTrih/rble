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
        collections::{HashMap, VecDeque},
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

    // Window coordinates, in logical pixels. Keep the full panel bounds so
    // even a few pixels of overlap follow the correct part of a rounded edge.
    #[repr(C)]
    #[derive(Clone, Copy, PartialEq)]
    struct Cut {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        radius: i32,
    }
    #[derive(Default, Clone, PartialEq)]
    struct Panels {
        cuts: Vec<Cut>,
        shade: slint::Color,
        modal: bool,
        // The logical area can stay identical when moving between monitors.
        #[cfg(windows)]
        scale: f32,
    }

    struct Frame {
        view: WebView,
        area: Area,
        panels: Panels,
        navigated: Rc<Cell<bool>>,
        check: Timer,
        hidden: bool,
        slow: bool,
        #[cfg(feature = "preview")]
        serial: u64,
    }
    impl Frame {
        fn create(app: &MainWindow, src: &str, area: Area, panels: &Panels) -> Option<Self> {
            let allowed = player_url(src)?;
            let navigated = Rc::new(Cell::new(false));
            let ready = navigated.clone();
            let window = app.as_weak();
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
                    .with_on_page_load_handler(move |event, _| {
                        if matches!(event, wry::PageLoadEvent::Finished) {
                            ready.set(true);
                            if let Some(app) = window.upgrade() {
                                app.global::<State>().invoke_arrange_players();
                            }
                        }
                    })
                    .with_initialization_script(
                        "document.addEventListener('play', e => { if (document.hidden) e.target.pause() }, true)",
                    )
                    .with_hotkeys_zoom(false)
                    .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
                    .with_navigation_handler(move |url| url == allowed)
                    .with_download_started_handler(|_, _| false)
                    .with_permission_handler(|_| wry::PermissionResponse::Deny)
                    .build_as_child(parent)
                    .ok()
            })??;
            let mut frame = Self {
                view,
                area,
                panels: Panels::default(),
                navigated,
                check: Timer::default(),
                hidden: true,
                slow: false,
                #[cfg(feature = "preview")]
                serial: {
                    static CREATED: std::sync::atomic::AtomicU64 =
                        std::sync::atomic::AtomicU64::new(0);
                    CREATED.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                },
            };
            frame.position(area, panels)?;
            Some(frame)
        }
        #[cfg(target_os = "macos")]
        fn place(&self, a: Area, panels: &Panels) -> Option<()> {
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
                    cuts: *const Cut,
                    count: usize,
                    modal: bool,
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
                    panels.cuts.as_ptr(),
                    panels.cuts.len(),
                    panels.modal,
                );
            }
            Some(())
        }
        #[cfg(windows)]
        fn place(&self, a: Area, panels: &Panels) -> Option<()> {
            use windows_sys::Win32::{
                Graphics::Gdi::{
                    CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, RDW_ALLCHILDREN,
                    RDW_INVALIDATE, RDW_NOERASE, RGN_DIFF, RedrawWindow, SetWindowRgn,
                },
                UI::{
                    HiDpi::GetDpiForWindow,
                    Input::KeyboardAndMouse::EnableWindow,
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
                let (x, y) = (px(a.left), px(a.top - a.cut));
                for cut in &panels.cuts {
                    let d = px(2 * cut.radius);
                    let mask = CreateRoundRectRgn(
                        px(cut.left) - x,
                        px(cut.top) - y,
                        px(cut.right) - x + 1,
                        px(cut.bottom) - y + 1,
                        d,
                        d,
                    );
                    if mask.is_null() {
                        DeleteObject(region);
                        return None;
                    }
                    let result = CombineRgn(region, region, mask, RGN_DIFF);
                    DeleteObject(mask);
                    if result == 0 {
                        DeleteObject(region);
                        return None;
                    }
                }
                // A disabled child passes pointer events to its parent, so
                // clicking outside a menu dismisses it instead of playing video.
                if panels.modal != self.panels.modal {
                    EnableWindow(hwnd, i32::from(!panels.modal));
                }
                if SetWindowRgn(hwnd, region, 0) == 0 {
                    DeleteObject(region);
                    return None;
                }
                if SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    x,
                    y,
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
        fn position(&mut self, area: Area, panels: &Panels) -> Option<()> {
            // Tint only on changes, including navigation finishing under a
            // menu. Hit testing and occlusion are enforced natively.
            let shade = panels.shade;
            let loaded = self.navigated.replace(false);
            if shade != self.panels.shade || (loaded && shade.alpha() != 0) {
                let script = if shade.alpha() == 0 {
                    "document.getElementById('rble-shade')?.remove()".to_owned()
                } else {
                    let rgba = shade.as_argb_encoded().rotate_left(8);
                    format!(
                        r#"(() => {{
                        const layer = document.getElementById('rble-shade') || document.createElement('div');
                        layer.id = 'rble-shade';
                        layer.style.cssText = 'position:fixed;inset:0;z-index:2147483647;pointer-events:none;background:#{rgba:08x}';
                        document.documentElement.appendChild(layer);
                    }})()"#
                    )
                };
                let _ = self.view.evaluate_script(&script);
            }
            if self.area == area && !self.hidden && &self.panels == panels {
                return Some(());
            }
            self.place(area, panels)?;
            self.area = area;
            self.panels.clone_from(panels);
            if self.hidden {
                self.view.set_visible(true).ok()?;
                self.hidden = false;
            }
            Some(())
        }
        fn conceal(&mut self) -> Option<()> {
            self.hidden = true;
            self.slow = false;
            self.view
                .evaluate_script("document.querySelectorAll('video,audio').forEach(v=>v.pause())")
                .ok()?;
            self.view.set_visible(false).ok()?;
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
            Some(())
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
    const KEEP_FOR: Duration = Duration::from_secs(90);
    const MAX_PARKED: usize = 2;
    #[derive(Default)]
    struct Host {
        queued: Cell<bool>,
        generation: Cell<u64>,
        requested: RefCell<HashMap<Key, Area>>,
        panels: RefCell<Panels>,
        active: RefCell<HashMap<Key, Option<Frame>>>,
        parked: RefCell<VecDeque<(Key, Frame)>>,
        dirty: Cell<bool>,
        measure: Timer,
        commit: Timer,
    }

    impl Host {
        fn suspend(self: &Rc<Self>, app: &MainWindow) {
            self.generation.set(self.generation.get().wrapping_add(1));
            self.queued.set(false);
            self.dirty.set(false);
            self.measure.stop();
            self.commit.stop();
            self.requested.borrow_mut().clear();
            self.panels.take();
            if app.window().is_visible() && app.global::<State>().get_players_retained() {
                self.park_except(&HashMap::new());
            } else {
                self.active.borrow_mut().clear();
                self.parked.borrow_mut().clear();
            }
        }

        // Only two recently hidden children survive. Their own one-shot timers
        // replace the navigation check, so a prior check cannot evict a parked child.
        fn park_except(self: &Rc<Self>, wanted: &HashMap<Key, Area>) {
            let mut parked = self.parked.borrow_mut();
            for (key, frame) in self
                .active
                .borrow_mut()
                .extract_if(|key, _| !wanted.contains_key(key))
            {
                let Some(mut frame) = frame else { continue };
                if frame.conceal().is_none() {
                    continue;
                }
                let weak = Rc::downgrade(self);
                let expiring = key.clone();
                frame.check.start(TimerMode::SingleShot, KEEP_FOR, move || {
                    if let Some(host) = weak.upgrade() {
                        host.parked.borrow_mut().retain(|(k, _)| *k != expiring);
                    }
                });
                parked.push_back((key, frame));
                // A returning child might still be in the queue until the
                // placement pass below. Never evict it in favour of a new one.
                if parked.len() > MAX_PARKED
                    && let Some(i) = parked.iter().position(|(k, _)| !wanted.contains_key(k))
                {
                    parked.remove(i);
                }
            }
        }

        fn take_parked(&self, key: &Key) -> Option<Frame> {
            let mut parked = self.parked.borrow_mut();
            let i = parked.iter().position(|(k, _)| k == key)?;
            let (_, frame) = parked.remove(i)?;
            frame.check.stop();
            Some(frame)
        }
        fn layout(self: &Rc<Self>, app: &MainWindow) {
            if !app.window().is_visible() || !app.global::<State>().get_players_enabled() {
                self.suspend(app);
                return;
            }
            let wanted = self.requested.take();
            let panels = self.panels.take();
            #[cfg(windows)]
            let panels = Panels {
                scale: app.window().scale_factor(),
                ..panels
            };
            // Only the in-window full video viewer completely replaces chat.
            // An independent photo window doesn't cover native chat controls.
            let movie = app.global::<State>().get_inline_viewer();
            let generation = self.generation.get();
            self.park_except(&wanted);
            for (key, area) in wanted {
                // Creating a native WebView2 controller can pump window messages.
                // Do not hold a RefCell borrow or a Slint controller across it.
                if let Some(frame) = self.active.borrow_mut().get_mut(&key) {
                    if let Some(child) = frame {
                        let placed = match (movie, child.hidden) {
                            (true, false) => child.conceal(),
                            (true, true) => Some(()),
                            (false, _) => child.position(area, &panels),
                        };
                        if placed.is_none() {
                            *frame = None;
                        }
                    }
                    continue;
                }
                if movie {
                    continue;
                }
                let frame = self
                    .take_parked(&key)
                    .and_then(|mut frame| frame.position(area, &panels).map(|()| frame))
                    .or_else(|| Frame::create(app, &key.1, area, &panels));
                if self.generation.get() != generation {
                    return;
                }
                if let Some(created) = &frame {
                    self.verify(app, key.clone(), created, false);
                }
                self.active.borrow_mut().insert(key, frame);
            }
            app.global::<State>()
                .set_player_unavailable(self.active.borrow().values().any(Option::is_none));
            self.queued.set(false);
            if self.dirty.replace(false) {
                app.global::<State>().invoke_arrange_players();
            }
        }

        // Slow networks and lazy players may show only a poster at first.
        // Require two failed checks while continuously visible before offering retry.
        fn verify(self: &Rc<Self>, app: &MainWindow, key: Key, frame: &Frame, retry: bool) {
            use std::sync::{
                Arc,
                atomic::{AtomicBool, Ordering},
            };
            let weak = Rc::downgrade(self);
            let window = app.as_weak();
            frame
                .check
                .start(TimerMode::SingleShot, Duration::from_secs(if retry { 40 } else { 20 }), move || {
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
                            if (v && !v.error && (!v.paused || v.readyState > 0 || v.duration > 0 || v.poster)) return true;
                            return !!(v || window.player) && !v?.error &&
                                /\b(?!00:00)\d{2,}:\d\d\b/.test(document.body.innerText);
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
                        .start(TimerMode::SingleShot, Duration::from_secs(5), move || {
                            if ok.load(Ordering::Relaxed) {
                                return;
                            }
                            if let (Some(host), Some(app)) = (weak.upgrade(), window.upgrade()) {
                                if retry {
                                    // Page scripts and their responses can be throttled. Never
                                    // destroy the video on a timer, even after both checks miss.
                                    if let Some(Some(frame)) = host.active.borrow_mut().get_mut(&key) {
                                        frame.slow = true;
                                    }
                                    app.global::<State>().invoke_arrange_players();
                                } else if let Some(Some(frame)) = host.active.borrow().get(&key) {
                                    host.verify(&app, key.clone(), frame, true);
                                }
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
                ui.set_account_menu(true);
                let serial = baseline.get().unwrap().0;
                for step in 1..=7 {
                    let (host, window) = (host.clone(), window.clone());
                    Timer::single_shot(Duration::from_millis(480 * step), move || {
                        let app = window.unwrap();
                        let ui = app.global::<State>();
                        if step <= 5 {
                            assert!(
                                host.parked.borrow().is_empty(),
                                "modal parked a visible video"
                            );
                            let active = host.active.borrow();
                            assert_eq!(active.len(), 1);
                            let frame = active.values().next().unwrap().as_ref().unwrap();
                            assert_eq!(frame.serial, serial, "modal recreated native player");
                            assert_eq!(frame.hidden, step == 4, "only the movie replaces chat");
                            assert_eq!(frame.panels.modal, step <= 2, "modal state at step {step}");
                            assert_eq!(frame.panels.cuts.len(), usize::from(step <= 2));
                            #[cfg(target_os = "macos")]
                            {
                                use wry::WebViewExtMacOS;
                                unsafe extern "C" {
                                    fn rble_check_player(
                                        view: *const std::ffi::c_void,
                                        hidden: bool,
                                        modal: bool,
                                    ) -> bool;
                                }
                                let view = frame.view.webview();
                                // SAFETY: read the live WKWebView on the AppKit thread.
                                assert!(unsafe {
                                    rble_check_player(
                                        objc2::rc::Retained::as_ptr(&view).cast(),
                                        step == 4,
                                        step <= 2,
                                    )
                                });
                            }
                        }
                        match step {
                            1 => {
                                ui.set_account_menu(false);
                                ui.set_card_x(440.);
                                ui.set_card_y(370.);
                                ui.set_card_open(true);
                            }
                            2 => {
                                ui.set_card_open(false);
                                ui.set_viewer(true);
                            }
                            3 => ui.set_video(true),
                            4 => {
                                ui.set_viewer(false);
                                ui.set_video(false);
                            }
                            5 => {
                                println!(
                                    "PASS live account menu, member card, photo and full video reuse"
                                );
                                ui.set_posts(Default::default());
                                ui.set_has_players(false);
                            }
                            6 => {
                                assert!(host.active.borrow().is_empty());
                                assert_eq!(host.parked.borrow().front().unwrap().1.serial, serial);
                                ui.set_game(true);
                            }
                            _ => {
                                assert!(host.parked.borrow().is_empty());
                                println!(
                                    "PASS native inline player URL, bounds, channel parking and game cleanup"
                                );
                                let _ = slint::quit_event_loop();
                            }
                        }
                    });
                }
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
        let window = app.as_weak();
        ui.on_clear_players(move || {
            if let Some(app) = window.upgrade() {
                frames.suspend(&app);
            }
        });
        let frames = host.clone();
        ui.on_player_slow(move |id, src, _sample| {
            frames
                .active
                .borrow()
                .get(&(id, src))
                .and_then(Option::as_ref)
                .is_some_and(|f| f.slow)
        });
        let frames = host.clone();
        ui.on_retry_player(move |id, src| {
            frames.active.borrow_mut().remove(&(id, src));
        });
        let frames = host.clone();
        ui.on_player_panel(move |x, y, w, h, radius, shade, modal| {
            let mut panels = frames.panels.borrow_mut();
            panels.modal |= modal;
            if shade.alpha() > panels.shade.alpha() {
                panels.shade = shade;
            }
            panels.cuts.push(Cut {
                left: x.floor() as i32,
                top: y.floor() as i32,
                right: (x + w).ceil() as i32,
                bottom: (y + h).ceil() as i32,
                radius: radius.round() as i32,
            });
        });
        let frames = host.clone();
        ui.on_player_frame(move |id, src, x, y, w, h, top, bottom| {
            if let Some(area) = Area::clipped(x, y, w, h, top, bottom) {
                let key = (id, src);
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
                        host.suspend(&app);
                        return;
                    }
                    host.requested.borrow_mut().clear();
                    host.panels.take();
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
