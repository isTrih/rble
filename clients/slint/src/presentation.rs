//! Tray hide destroys Slint's native window and GPU surface. Never keep a
//! winit handle alive across hide or restore from Windows' icon position.
use crate::controller::{Controller, with_app};
use slint::{
    Timer, Window,
    winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent},
};
use std::{cell::Cell, rc::Rc, time::Duration};

/// Slint caches the declarative level, but destroy-on-hide recreates a
/// normal native window. Apply it once to *each* new surface. Waiting for
/// the first draw also covers a show deferred to the next event-loop turn.
pub fn show_overlay(window: &Window) -> Result<(), slint::PlatformError> {
    use slint::winit_030::winit::window::WindowLevel;
    let pending = Cell::new(true);
    window.on_winit_window_event(move |window, event| {
        if pending.get() && matches!(event, WindowEvent::RedrawRequested) {
            pending.set(false);
            window.with_winit_window(|w| w.set_window_level(WindowLevel::AlwaysOnTop));
        }
        EventResult::Propagate
    });
    window.show()
}

#[derive(Default)]
pub struct Presentation {
    pending_hide: Cell<bool>,
    focus_on_create: Cell<bool>,
    #[cfg(windows)]
    placement: Cell<Option<placement::Frame>>,
}

impl Presentation {
    pub fn attach(window: &Window, main: bool) -> Rc<Self> {
        let state = Rc::new(Self::default());
        if main {
            let state = state.clone();
            window.on_close_requested(move || {
                state.queue_hide();
                slint::CloseRequestResponse::KeepWindowShown
            });
        }
        let view = state.clone();
        window.on_winit_window_event(move |window, event| {
            if view.focus_on_create.get() {
                view.activate(window);
            }
            match event {
                WindowEvent::Focused(false) if main => {
                    Timer::single_shot(Duration::ZERO, || with_app(|c| c.press(false)));
                }
                WindowEvent::Resized(_) | WindowEvent::Occluded(true) | WindowEvent::Moved(_)
                    if window.with_winit_window(|w| w.is_minimized() == Some(true))
                        == Some(true) =>
                {
                    if main {
                        view.queue_hide();
                        // Win32 emits a zero-size resize before our deferred
                        // hide. Do not mark the replacement surface occluded.
                        #[cfg(windows)]
                        return EventResult::PreventDefault;
                    } else {
                        cancel_check();
                    }
                }
                WindowEvent::Occluded(true) | WindowEvent::Destroyed if !main => cancel_check(),
                WindowEvent::Resized(_) | WindowEvent::Moved(_) | WindowEvent::Focused(true) => {
                    if matches!(event, WindowEvent::Focused(true)) {
                        view.pending_hide.set(false);
                    }
                    #[cfg(windows)]
                    if let Some(frame) = placement::Frame::capture(window) {
                        view.placement.set(Some(frame));
                    }
                }
                _ => (),
            }
            EventResult::Propagate
        });
        state
    }

    pub(crate) fn queue_hide(self: &Rc<Self>) {
        if self.pending_hide.replace(true) {
            return;
        }
        let state = self.clone();
        Timer::single_shot(Duration::ZERO, move || {
            if state.pending_hide.take() {
                with_app(Controller::hide);
            }
        });
    }

    pub fn show(&self, window: &Window) -> Result<(), slint::PlatformError> {
        // A restore can race with Resized + Occluded from the previous HWND.
        self.pending_hide.set(false);
        #[cfg(windows)]
        if !window.has_winit_window()
            && let Some(frame) = self.placement.get()
        {
            frame.restore(window);
        }
        window.set_minimized(false);
        window.show()?;
        // On recreation show() queues the window until winit's next event.
        // Existing (including minimized login) windows can activate now.
        self.focus_on_create.set(true);
        self.activate(window);
        Ok(())
    }

    fn activate(&self, window: &Window) {
        window.with_winit_window(|w| {
            if w.is_visible() == Some(false) {
                return;
            }
            self.focus_on_create.set(false);
            if w.is_minimized() == Some(true) {
                w.set_minimized(false);
            }
            w.focus_window();
            w.request_redraw();
        });
    }
}

fn cancel_check() {
    Timer::single_shot(Duration::ZERO, || with_app(|c| c.check("cancel")));
}

#[cfg(any(test, windows))]
mod placement {
    use slint::{PhysicalPosition, PhysicalSize};
    #[cfg(windows)]
    use slint::{Window, winit_030::WinitWindowAccessor};

    #[derive(Clone, Copy)]
    pub(super) struct Frame {
        position: PhysicalPosition,
        size: PhysicalSize,
    }

    impl Frame {
        // Allow partly off-screen windows and monitors left of the primary
        // display. A usable section of the title bar must remain reachable.
        fn fit(self, left: i32, top: i32, right: i32, bottom: i32) -> Self {
            let PhysicalPosition { x, y } = self.position;
            let width = self.size.width as i32;
            let height = self.size.height as i32;
            if x + width >= left + 96 && x <= right - 96 && y >= top - 12 && y < bottom - 32 {
                return self;
            }
            Self {
                position: PhysicalPosition::new(
                    left + (right - left - width).max(0) / 2,
                    top + (bottom - top - height).max(0) / 2,
                ),
                ..self
            }
        }

        #[cfg(windows)]
        pub(super) fn capture(window: &Window) -> Option<Self> {
            window.with_winit_window(|w| {
                if w.is_minimized() == Some(true) || w.is_maximized() {
                    return None;
                }
                let pos = w.outer_position().ok()?;
                let size = w.inner_size();
                (size.width > 0 && size.height > 0).then_some(Self {
                    position: PhysicalPosition::new(pos.x, pos.y),
                    size: PhysicalSize::new(size.width, size.height),
                })
            })?
        }

        #[cfg(windows)]
        pub(super) fn restore(self, window: &Window) {
            use windows_sys::Win32::{
                Foundation::RECT,
                Graphics::Gdi::{
                    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect,
                },
            };
            let rect = RECT {
                left: self.position.x,
                top: self.position.y,
                right: self.position.x + self.size.width as i32,
                bottom: self.position.y + self.size.height as i32,
            };
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: the rectangle and correctly sized output buffer live
            // throughout these synchronous calls. No monitor handle is retained.
            let found = unsafe {
                let monitor = MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST);
                !monitor.is_null() && GetMonitorInfoW(monitor, &mut info) != 0
            };
            let area = info.rcWork;
            let frame = if found {
                self.fit(area.left, area.top, area.right, area.bottom)
            } else {
                self
            };
            window.set_position(frame.position);
            window.set_size(frame.size);
        }
    }

    #[test]
    fn keep_secondary_monitor_but_recover_icon_or_detached_positions() {
        let frame = Frame {
            position: PhysicalPosition::new(-1650, 44),
            size: PhysicalSize::new(1160, 744),
        };
        assert_eq!(frame.fit(-1920, 0, 0, 1040).position, frame.position);
        let center = PhysicalPosition::new(380, 148);
        assert_eq!(frame.fit(0, 0, 1920, 1040).position, center);
        let icon = Frame {
            position: PhysicalPosition::new(-32000, -32000),
            ..frame
        };
        assert_eq!(icon.fit(0, 0, 1920, 1040).position, center);
        assert_eq!(
            icon.fit(0, 0, 960, 620).position,
            PhysicalPosition::new(0, 0)
        );
    }
}
