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
        collections::HashMap,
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
                position: LogicalPosition::new(self.left, self.top).into(),
                size: LogicalSize::new(self.width, self.visible).into(),
            }
        }
    }

    // Only a canonical source produced by rble-core may be used as an HTML
    // attribute. Both the normal message URL and message HTML are untrusted.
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

    struct Frame {
        view: WebView,
        area: Area,
    }
    impl Frame {
        fn create(app: &MainWindow, src: &str, area: Area) -> Option<Self> {
            if !accepted(src) {
                return None;
            }
            let allowed = src.to_owned();
            let html = format!(
                r#"<!doctype html><meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none';frame-src https://player.bilibili.com;style-src 'unsafe-inline'">
<style>body{{margin:0;overflow:hidden;background:#111}}iframe{{position:absolute;width:100%;border:0}}</style>
<iframe style="height:{}px;top:-{}px" src="{}" sandbox="allow-scripts allow-same-origin" title="哔哩哔哩视频" referrerpolicy="no-referrer" allowfullscreen></iframe>"#,
                area.height,
                area.cut,
                src.replace('&', "&amp;")
            );
            let view = app.window().with_winit_window(|parent| {
                WebViewBuilder::new()
                    .with_html(html)
                    .with_bounds(area.bounds())
                    .with_focused(false)
                    .with_devtools(false)
                    .with_incognito(true)
                    .with_clipboard(false)
                    .with_autoplay(false)
                    .with_hotkeys_zoom(false)
                    .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
                    .with_navigation_handler(move |url| url == "about:blank" || url == allowed)
                    .with_download_started_handler(|_, _| false)
                    .with_permission_handler(|_| wry::PermissionResponse::Deny)
                    .build_as_child(parent)
                    .ok()
            })??;
            Some(Self { view, area })
        }
        fn position(&mut self, area: Area) {
            if self.area == area {
                return;
            }
            // Clip the outer child at the transcript edges while keeping the
            // actual player 16:9. Only numeric layout values enter the wrapper.
            if (self.area.height, self.area.cut) != (area.height, area.cut) {
                let _=self.view.evaluate_script(&format!("document.querySelector('iframe')?.setAttribute('style','height:{}px;top:-{}px')", area.height,area.cut));
            }
            let _ = self.view.set_bounds(area.bounds());
            self.area = area;
        }
    }

    type Key = (slint::SharedString, slint::SharedString);
    #[derive(Default)]
    struct Host {
        queued: Cell<bool>,
        generation: Cell<u64>,
        requested: RefCell<HashMap<Key, Area>>,
        active: RefCell<HashMap<Key, Option<Frame>>>,
        measure: Timer,
        commit: Timer,
    }

    impl Host {
        fn clear(&self) {
            self.generation.set(self.generation.get().wrapping_add(1));
            self.queued.set(false);
            self.measure.stop();
            self.commit.stop();
            self.requested.borrow_mut().clear();
            self.active.borrow_mut().clear();
        }
        fn layout(&self, app: &MainWindow) {
            if !app.window().is_visible() || !app.global::<State>().get_players_enabled() {
                self.clear();
                return;
            }
            let wanted = self.requested.take();
            let generation = self.generation.get();
            self.active
                .borrow_mut()
                .retain(|key, _| wanted.contains_key(key));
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
                self.active.borrow_mut().insert(key, frame);
            }
            app.global::<State>()
                .set_player_unavailable(self.active.borrow().values().any(Option::is_none));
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
        Timer::single_shot(Duration::from_secs(8), move || {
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
                assert!(area.visible > 80 && area.width > 200);
                println!(
                    "Native player {} x {}, visible {}",
                    area.width, area.height, area.visible
                );
                let confirmed = response.clone();
                frame.view.evaluate_script_with_callback(
                    r#"(() => { const f=document.querySelector('iframe'); return !!f && document.readyState==='complete' && f.clientWidth > 200 && f.clientHeight > 80 && f.src==='https://player.bilibili.com/player.html?isOutside=true&bvid=BV1Y3mfzdEeC&autoplay=0' })()"#,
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
                    "official iframe not ready"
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
        ui.on_player_frame(move |id, src, x, y, w, h, top, bottom| {
            if let Some(area) = Area::clipped(x, y, w, h, top, bottom) {
                frames.requested.borrow_mut().insert((id, src), area);
            }
        });
        // Sample once after a layout change, then reconcile all visible rows
        // together. Virtual rows may be recycled without a destruction callback.
        let window = app.as_weak();
        ui.on_arrange_players(move || {
            if host.queued.replace(true) {
                return;
            }
            let window = window.clone();
            let shared = Rc::downgrade(&host);
            host.measure
                .start(TimerMode::SingleShot, Duration::ZERO, move || {
                    let (Some(host), Some(app)) = (shared.upgrade(), window.upgrade()) else {
                        return;
                    };
                    host.queued.set(false);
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
                        .start(TimerMode::SingleShot, Duration::from_millis(1), move || {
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
        fn html_uses_an_exact_player_origin_and_parameters() {
            let url = rble_desktop::links::bilibili(
                "https://www.bilibili.com/video/BV1Y3mfzdEeC?p=2",
                "",
            )
            .unwrap()
            .src;
            assert!(accepted(&url));
            assert!(!accepted(
                &url.replace("bilibili.com", "bilibili.com.example.org")
            ));
            for extra in ["#later", "&autoplay=1", "\" allow=\"microphone", "<script>"] {
                assert!(!accepted(&format!("{url}{extra}")));
            }
        }
    }
}
