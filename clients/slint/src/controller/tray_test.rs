//! Window lifecycle smoke test for a real Win32 desktop on hosted runners.
//! The software renderer avoids requiring a physical GPU in the runner.
use super::{LoginWindow, MainWindow, RbleTray, with_app};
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
            && w.available_monitors().any(|m| {
                let origin = m.position();
                let end = m.size();
                p.x + size.width as i32 > origin.x
                    && p.x < origin.x + end.width as i32
                    && p.y >= origin.y - 16
                    && p.y < origin.y + end.height as i32 - 32
            })
    }) == Some(true)
}

pub fn start(app: &MainWindow, login: &LoginWindow, tray: &RbleTray) -> Timer {
    let app = app.clone_strong();
    let login = login.clone_strong();
    let tray = tray.clone_strong();
    let start = Instant::now();
    let mut phase = 0;
    let mut cycles = 0;
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(120), move || {
        if start.elapsed() > Duration::from_secs(25) {
            eprintln!("Tray restore timed out in phase {phase}, cycle {cycles}");
            std::process::exit(1);
        }
        let main = app.window();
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
            3 if reachable(main) => main.set_minimized(true),
            4 if !main.is_visible() && !main.has_winit_window() => {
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
                cycles += 1;
                if cycles == 3 {
                    println!(
                        "PASS login restore and three minimize / destroy / tray restore cycles"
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
