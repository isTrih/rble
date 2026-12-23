//! A single on-demand image window. The main window owns media requests,
//! cache leases and chat permissions. The child never owns a session.
use crate::{MainWindow, PhotoSequence, PhotoWindow, Post, State};
use slint::{CloseRequestResponse, ComponentHandle, PlatformError, winit_030::WinitWindowAccessor};
use slint::{Model, ModelRc, SharedString, VecModel};
use std::{cell::RefCell, rc::Rc, time::Duration};

// Snapshot only keys at click time. Reusing the same upload in two messages
// must not make the second click jump back to its first occurrence.
pub fn sequence(posts: ModelRc<Post>, post_id: SharedString, key: SharedString) -> PhotoSequence {
    let mut keys = Vec::new();
    let mut index = None;
    for post in posts.iter().filter(|post| !post.removed) {
        for file in post
            .files
            .iter()
            .filter(|file| !file.video && file.url.is_empty())
        {
            let mut append = |photo: SharedString| {
                if !matches!(super::parse(&photo), Some(super::Preview::Image(_))) {
                    return;
                }
                if post.key == post_id && photo == key && index.is_none() {
                    index = Some(keys.len() as i32);
                }
                keys.push(photo);
            };
            if file.photos.row_count() == 0 {
                append(file.key);
            } else {
                file.photos.iter().for_each(append);
            }
        }
    }
    match index {
        Some(index) => PhotoSequence {
            keys: ModelRc::new(VecModel::from(keys)),
            index,
        },
        None => PhotoSequence::default(),
    }
}

pub type Gallery = Rc<RefCell<Option<PhotoWindow>>>;

pub fn install(app: &MainWindow) -> Gallery {
    let gallery = Gallery::default();
    let slot = gallery.clone();
    let main = app.as_weak();
    app.on_present_photo(move || {
        let Some(main) = main.upgrade() else { return };
        if sync(&main, &mut slot.borrow_mut()).is_err() {
            let ui = main.global::<State>();
            ui.invoke_file("close".into(), "".into());
            super::fail(&ui, "无法打开图片窗口。");
        }
    });
    gallery
}

fn sync(app: &MainWindow, slot: &mut Option<PhotoWindow>) -> Result<(), PlatformError> {
    let data = app.get_current_media();
    if !data.active || data.video {
        if let Some(panel) = slot.take() {
            panel.hide()?;
        }
        return Ok(());
    }
    if let Some(panel) = slot {
        // A click in chat should also bring a minimized preview back. Loading
        // progress and forwarding status must never steal keyboard focus.
        let opened = panel.get_data().request != data.request;
        let ui = panel.global::<State>();
        ui.set_media_ready(data.media_ready);
        ui.set_skin_revision(data.skin_revision);
        panel.set_data(data);
        if opened {
            panel.window().set_minimized(false);
            panel.window().with_winit_window(|w| w.focus_window());
        }
        return Ok(());
    }

    let panel = PhotoWindow::new()?;
    crate::presentation::secondary_surface(panel.window());
    let ui = panel.global::<State>();
    let source = app.global::<State>();
    ui.set_apple(source.get_apple());
    ui.set_brand(source.get_brand());
    ui.set_theme_font(source.get_theme_font());
    ui.set_accent(source.get_accent());
    ui.set_tint(source.get_tint());
    ui.on_thumbnail(crate::media::thumbnail::sample);
    ui.on_pieces(crate::view::pieces);
    ui.set_media_ready(data.media_ready);
    ui.set_skin_revision(data.skin_revision);
    ui.set_painting(true);
    ui.on_skin(super::ornaments::get);
    ui.on_load_skin(super::ornaments::request);
    let main = app.as_weak();
    let child = panel.as_weak();
    ui.on_file(move |op, value| {
        let (Some(main), Some(child)) = (main.upgrade(), child.upgrade()) else {
            return;
        };
        let ui = main.global::<State>();
        if !ui.get_viewer() || ui.get_video() || ui.get_viewer_request() != child.get_data().request
        {
            return;
        }
        if op == "turn" {
            if let Ok(index) = value.parse() {
                ui.invoke_view_photo(ui.get_album(), index);
            }
        } else {
            ui.invoke_file(op, value);
        }
    });
    let child = panel.as_weak();
    panel.window().on_close_requested(move || {
        // Leave the native event handler before releasing its surface.
        let child = child.clone();
        let request = child.upgrade().map(|p| p.get_data().request);
        slint::Timer::single_shot(Duration::ZERO, move || {
            if let Some(panel) = child.upgrade()
                && Some(panel.get_data().request) == request
            {
                panel
                    .global::<State>()
                    .invoke_file("close".into(), "".into());
            }
        });
        CloseRequestResponse::KeepWindowShown
    });
    panel.set_data(data);
    panel.show()?;
    *slot = Some(panel);
    Ok(())
}
