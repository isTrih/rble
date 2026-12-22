//! Exercise the actual native viewer without a session or the system clipboard.
use crate::{
    MainWindow, State,
    media::photos::{Gallery, install},
};
use slint::{
    ComponentHandle, LogicalPosition, ModelRc, Timer, VecModel, Window,
    platform::{Key, PointerEventButton, WindowEvent},
};
use std::{path::PathBuf, time::Duration};

fn drag(window: &Window, position: LogicalPosition, end: LogicalPosition) {
    let button = PointerEventButton::Left;
    window.dispatch_event(WindowEvent::PointerMoved { position });
    window.dispatch_event(WindowEvent::PointerPressed { position, button });
    window.dispatch_event(WindowEvent::PointerMoved { position: end });
    window.dispatch_event(WindowEvent::PointerReleased {
        position: end,
        button,
    });
}

fn key(window: &Window, key: Key) {
    window.dispatch_event(WindowEvent::KeyPressed { text: key.into() });
    window.dispatch_event(WindowEvent::KeyReleased { text: key.into() });
}

fn open(ui: &State) {
    ui.invoke_view_photo(
        ModelRc::new(VecModel::from(vec!["image/4".into(), "image/5".into()])),
        1,
    );
}

pub(super) fn verify(app: MainWindow, dir: PathBuf) {
    let gallery = install(&app);
    let ui = app.global::<State>();
    let weak = app.as_weak();
    ui.set_video(false);
    ui.set_about(false);
    ui.set_panel(0);
    ui.set_phase("connected".into());
    ui.set_connected(true);
    // Give the sample a solid edge so a white mat can be measured even
    // where the mascot itself is transparent.
    let fixture = include_str!("../../../assets/rble.svg").replace(
        "</defs>",
        r##"<linearGradient id="mint" x1="0" x2="0.5" y1="0" y2="1">
            <stop stop-color="#a6f1de"/><stop offset="1" stop-color="#4cb8c2"/>
        </linearGradient></defs><rect width="384" height="384" fill="url(#mint)"/>"##,
    );
    let image = slint::Image::load_from_svg_data(fixture.as_bytes()).unwrap();
    ui.on_file(move |op, _| {
        let app = weak.unwrap();
        let ui = app.global::<State>();
        match op.as_str() {
            "open" => {
                ui.set_viewer_request(ui.get_viewer_request().wrapping_add(1));
                ui.set_viewer(true);
                ui.set_viewing(true);
                ui.set_full_image(image.clone());
            }
            "back" => ui.set_choosing(false),
            "choose" => ui.set_choosing(true),
            "close" => {
                ui.set_viewer(false);
                ui.set_viewing(false);
                ui.set_full_image(Default::default());
                ui.set_album(ModelRc::default());
            }
            _ => (),
        }
    });
    open(&ui);
    step(app, dir, gallery, 0, 30);
}

// Yield between native events so Slint can create, update and tear down the
// surface. Waiting for the first swapchain is only needed by this fixture.
fn step(app: MainWindow, dir: PathBuf, gallery: Gallery, index: u8, tries: u8) {
    Timer::single_shot(Duration::from_millis(120), move || {
        let ui = app.global::<State>();
        assert!(app.window().is_visible() && ui.get_connected());
        assert!(!ui.get_inline_viewer());
        let panel = gallery.borrow().as_ref().map(ComponentHandle::clone_strong);
        if matches!(index, 3 | 5 | 7 | 9) {
            assert!(!ui.get_viewer());
            // Closing is posted after the native callback returns. A busy
            // build machine may deliver the timer first on a throttled tick.
            if panel.is_some() && tries > 0 {
                step(app, dir, gallery, index, tries - 1);
                return;
            }
            assert!(
                panel.is_none(),
                "the closed viewer must release its surface"
            );
            if index == 9 {
                println!(
                    "PASS standalone gallery, navigation, forwarding, zoom, outside click, platform close button, Esc and native close"
                );
                slint::quit_event_loop().unwrap();
                return;
            }
            open(&ui);
        } else if let Some(panel) = panel.filter(|p| p.window().take_snapshot().is_ok()) {
            let window = panel.window();
            let size = window.size().to_logical(window.scale_factor());
            let center = LogicalPosition::new(size.width / 2., size.height / 2.);
            let edge = LogicalPosition::new(24., center.y);
            match index {
                0 => {
                    assert!(window.is_visible());
                    assert_eq!(panel.get_data().index, 1);
                    super::snapshot(&panel, &dir.join("windows-viewer.png")).unwrap();
                    let scale = window.scale_factor();
                    let pixels = window.take_snapshot().unwrap();
                    let x = pixels.width() as usize / 2;
                    let white = (0..pixels.height() as usize)
                        .skip((44. * scale) as usize)
                        .take(((size.height * 0.15) * scale) as usize)
                        .filter(|y| {
                            let pos = (x + *y * pixels.width() as usize) * 4;
                            pixels.as_bytes()[pos..pos + 3].iter().all(|v| *v >= 252)
                        })
                        .count() as f32
                        / scale;
                    assert!(
                        (6.0..=8.0).contains(&white),
                        "measured {white} logical pixels of mat"
                    );
                    println!("PASS measured {white} logical pixels of white mat");
                    drag(window, center, center);
                    assert!(ui.get_viewer());
                    window.dispatch_event(WindowEvent::PointerScrolled {
                        position: center,
                        delta_x: 0.,
                        delta_y: 90.,
                    });
                    drag(window, center, edge);
                    assert!(ui.get_viewer(), "a pan must not dismiss the image");
                    key(window, Key::LeftArrow);
                    assert_eq!(ui.get_photo_index(), 0);
                }
                1 => {
                    assert_eq!(panel.get_data().index, 0);
                    let forward = LogicalPosition::new(size.width - 28., size.height - 29.);
                    drag(window, forward, forward);
                    assert!(ui.get_choosing());
                }
                2 => {
                    key(window, Key::Escape);
                    assert!(!ui.get_choosing() && ui.get_viewer());
                    // Dismiss on the next event after the chooser disappears.
                    let panel = panel.clone_strong();
                    Timer::single_shot(Duration::from_millis(35), move || {
                        drag(panel.window(), edge, edge)
                    });
                }
                4 => {
                    let red = LogicalPosition::new(
                        if panel.global::<State>().get_apple() {
                            21.
                        } else {
                            size.width - 25.
                        },
                        17.,
                    );
                    window.dispatch_event(WindowEvent::PointerMoved { position: red });
                    super::snapshot(&panel, &dir.join("windows-viewer-hover.png")).unwrap();
                    drag(window, red, red);
                }
                6 => key(window, Key::Escape),
                8 => window.dispatch_event(WindowEvent::CloseRequested),
                _ => unreachable!(),
            }
        } else {
            assert!(tries > 0, "image window did not appear at step {index}");
            step(app, dir, gallery, index, tries - 1);
            return;
        }
        step(app, dir, gallery, index + 1, 30);
    });
}
