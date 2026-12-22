//! Window lifecycle smoke test for a real Win32 desktop on hosted runners.
//! The software renderer avoids requiring a physical GPU in the runner.
use super::{LoginWindow, MainWindow, RbleTray, State, with_app};
use slint::{ComponentHandle, Timer, TimerMode, Window, winit_030::WinitWindowAccessor};
use std::time::{Duration, Instant};

fn reachable(window: &Window) -> bool {
    window.with_winit_window(|w| {
        if w.is_visible() != Some(true) || w.is_minimized() == Some(true) {
            return false;
        }
        let Ok(p) = w.outer_position() else {
            return false;
        };
        let size = w.inner_size();
        size.width > 0
            && size.height > 0
            // A sleeping Mac still has an NSScreen for this window even
            // though CGGetActiveDisplayList reports no active displays.
            && w.current_monitor().into_iter().chain(w.available_monitors()).any(|m| {
                let origin = m.position();
                let end = m.size();
                p.x + size.width as i32 > origin.x
                    && p.x < origin.x + end.width as i32
                    && p.y >= origin.y - 16
                    && p.y < origin.y + end.height as i32 - 32
            })
    }) == Some(true)
}

#[cfg(windows)]
fn panel_style(window: &Window, panel: bool) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongW, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    };
    window.with_winit_window(|w| {
        let RawWindowHandle::Win32(handle) = w.window_handle().unwrap().as_raw() else {
            return false;
        };
        // SAFETY: read the extended style of our own live, borrowed HWND.
        let style = unsafe { GetWindowLongW(handle.hwnd.get() as _, GWL_EXSTYLE) };
        let bits = WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
        if panel {
            style as u32 & (bits | WS_EX_APPWINDOW) == bits
        } else {
            style as u32 & bits == 0
        }
    }) == Some(true)
}

pub fn start(app: &MainWindow, login: &LoginWindow, tray: &RbleTray) -> Timer {
    let app = app.clone_strong();
    let login = login.clone_strong();
    let tray = tray.clone_strong();
    let start = Instant::now();
    let mut phase = 0;
    let mut last_phase = None;
    let mut cycles = 0;
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(120), move || {
        if start.elapsed() > Duration::from_secs(if cfg!(target_os = "macos") { 75 } else { 25 }) {
            eprintln!("Tray restore timed out in phase {phase}, cycle {cycles}");
            std::process::exit(1);
        }
        let main = app.window();
        let entered = last_phase.replace(phase) != Some(phase);
        if entered {
            let info = |w: &Window| w.with_winit_window(|w| (w.is_visible(), w.is_minimized(), w.outer_position().ok(), w.inner_size()));
            println!("phase {phase}: login={:?} main={:?}",info(login.window()),info(main));
        }
        if let Some(m) = rble_desktop::memory(){
            assert!(m.working_kib > 0 && m.peak_kib >= m.working_kib);
            assert!(m.private_working_kib.is_none_or(|n| n > 0 && n <= m.working_kib));
            println!("MEM phase={phase} cycle={cycles} working_kib={} private_kib={:?} commit_kib={} peak_kib={}",m.working_kib,m.private_working_kib,m.private_commit_kib,m.peak_kib);
        }
        match phase {
            0 if reachable(login.window()) => login.window().set_minimized(true),
            1 if login.window().with_winit_window(|w| w.is_minimized()) == Some(Some(true)) => {
                tray.invoke_restore();
            }
            2 if reachable(login.window()) => {
                // Exercise the signed-in window path without a live session.
                with_app(|c| {
                    c.account_id = 1;
                    c.show();
                    c.login.hide().unwrap();
                });
            }
            3 if reachable(main) => {
                if cycles == 0 {
                    main.set_minimized(true);
                } else if cycles == 2 {
                    with_app(|c| c.main_view.queue_hide());
                } else {
                    app.global::<State>().invoke_action("minimize".into());
                }
            }
            #[cfg(windows)]
            4 if cycles < 2 && main.with_winit_window(|w| w.is_minimized()) == Some(Some(true)) => {
                if cycles == 0 { main.set_minimized(false); } else { tray.invoke_restore(); }
            }
            4 if (!cfg!(windows) || cycles == 2) && !main.is_visible() && !main.has_winit_window() => {
                tray.invoke_restore();
                tray.invoke_restore();
            }
            5 if reachable(main) => {
                // An already queued minimize must not win over a restore.
                with_app(|c| {
                    c.main_view.queue_hide();
                    c.show();
                });
            }
            6 if reachable(main) => {
                app.global::<State>().set_connected(true);
                tray.invoke_toggle_float();
            }
            7..=9 => {
                let mut ready = false;
                with_app(|c| {
                    let overlay = c.overlay.window();
                    let width = overlay.size().width as f32 / overlay.scale_factor();
                    let height = overlay.size().height as f32 / overlay.scale_factor();
                    let expected = if phase == 8 { 312. } else { 56. };
                    let fixed = overlay.with_winit_window(|w| !w.is_resizable()) == Some(true);
                    ready = reachable(overlay) && (height - expected).abs() <= 1. && (width - 286.).abs() <= 1. && fixed;
                    #[cfg(windows)]
                    { ready &= panel_style(overlay, true) && panel_style(main, false); }
                    if entered {
                        println!("overlay {width}x{height} expected=286x{expected} fixed={fixed} reachable={}", reachable(overlay));
                        #[cfg(windows)]
                        println!("overlay style={}, main style={}", panel_style(overlay, true), panel_style(main, false));
                    }
                    if ready && phase < 9 { c.expand_float(); }
                });
                if !ready { return; }
                if phase == 9 { tray.invoke_toggle_float(); }
            }
            10 => {
                let mut destroyed = false;
                with_app(|c| destroyed = !c.overlay.window().has_winit_window());
                if !destroyed { return; }
                app.global::<State>().set_connected(false);
                cycles += 1;
                if cycles == 3 {
                    println!(
                        "PASS login restore and minimize / taskbar / tray restore and topmost overlay cycles"
                    );
                    slint::quit_event_loop().unwrap();
                    return;
                }
                phase = 3;
                return;
            }
            _ => return,
        }
        phase += 1;
    });
    timer
}
