//! Attachment IDs resolve to local, checked files. Only legacy external links
//! and links in message text can request the separate browser confirmation.
use crate::{Attachment as Tile, State, controller::with_app};
use rble_desktop::{
    Command, Desktop, MediaAction, MediaEvent, Preview,
    chat::{self, Attachment},
    render::TexturePool,
};
use slint::{Image, ModelRc, SharedString, VecModel};
#[cfg(any(windows, target_os = "macos"))]
mod clipboard;
#[cfg(any(windows, target_os = "macos"))]
pub use clipboard::paste_image;
#[cfg(not(any(windows, target_os = "macos")))]
pub fn paste_image() -> bool {
    false
}
use std::{cell::RefCell, collections::HashSet, path::PathBuf};

pub mod ornaments;

thread_local! {
    static SURFACES:RefCell<TexturePool<Preview, Image>>=RefCell::new(TexturePool::new(16*1024*1024));
}

pub fn avatar(id: Option<i64>) -> SharedString {
    id.map_or_else(SharedString::new, |id| format!("avatar/{id}").into())
}
pub fn tiles(items: &[Attachment]) -> ModelRc<Tile> {
    let items = items
        .iter()
        .filter_map(|part| {
            let mut tile = Tile {
                video: part.is_video(),
                ..Tile::default()
            };
            match part {
                Attachment::Image { upload_id } => tile.key = format!("image/{upload_id}").into(),
                Attachment::Video { upload_id } => tile.key = format!("video/{upload_id}").into(),
                Attachment::ExternalImage { url } | Attachment::ExternalVideo { url } => {
                    tile.url = crate::platform::web_target(url)?.into()
                }
            }
            Some(tile)
        })
        .collect::<Vec<_>>();
    ModelRc::new(VecModel::from(items))
}

fn parse(key: &str) -> Option<Preview> {
    let (kind, id) = key.split_once('/')?;
    let id = id.parse::<i64>().ok().filter(|n| *n > 0)?;
    match kind {
        "image" => Some(Preview::Image(id)),
        "video" => Some(Preview::Video(id)),
        "avatar" => Some(Preview::Avatar(id)),
        _ => None,
    }
}
pub fn picture(key: SharedString, _revision: i32) -> Image {
    parse(&key)
        .and_then(|target| SURFACES.with_borrow_mut(|pool| pool.get(&target).cloned()))
        .unwrap_or_default()
}
pub fn fetch(key: SharedString) {
    if let Some(target) = parse(&key) {
        // Slint can instantiate a row while the controller is projecting a model.
        let _ = slint::invoke_from_event_loop(move || with_app(|app| app.preview(target)));
    }
}
pub fn choose(kind: SharedString) {
    #[cfg(any(target_os = "macos", windows))]
    {
        let mut context = None;
        with_app(|app| context = app.selection(&kind));
        let Some(context) = context else { return };
        let dialog = rfd::FileDialog::new();
        let selected = match kind.as_str() {
            "image" | "avatar" | "cosmetic" => {
                dialog.add_filter("图片", &["jpg", "jpeg", "png", "webp"])
            }
            "video" => dialog.add_filter("视频", &["mp4", "mov", "m4v", "webm", "mkv"]),
            _ => return,
        }
        .pick_file();
        if let Some(path) = selected {
            with_app(|app| app.selected(&kind, context, path));
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = kind;
}
pub fn export_debug(path: PathBuf) {
    #[cfg(any(target_os = "macos", windows))]
    let _ = slint::invoke_from_event_loop(move || {
        let Some(dest) = rfd::FileDialog::new()
            .set_file_name("Rble-debug.jsonl")
            .save_file()
        else {
            return;
        };
        let _ = std::thread::Builder::new()
            .name("rble-export".into())
            .spawn(move || {
                let ok = dest != path && std::fs::copy(path, dest).is_ok();
                let _ = slint::invoke_from_event_loop(move || {
                    with_app(|c| {
                        c.update(if ok {
                            rble_desktop::Update::Notice {
                                message: "诊断记录已保存。",
                            }
                        } else {
                            rble_desktop::Update::Failure {
                                message: "无法保存诊断记录。",
                            }
                        })
                    })
                });
            });
    });
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = path;
}
fn send(desktop: &Desktop, action: MediaAction) -> bool {
    desktop.dispatch(Command::Media {
        action: Box::new(action),
    })
}
fn fail(ui: &State, reason: &str) {
    ui.set_error(true);
    ui.set_message(reason.into());
}

#[derive(Default)]
pub struct Files {
    pub generation: u64,
    waiting: HashSet<Preview>,
    pending: Option<String>,
    opening: Option<i64>,
    movie: Option<crate::movie::Movie>,
    ticket: u32,
    forward: Option<u32>,
    #[cfg(any(windows, target_os = "macos"))]
    pub pasted: Option<tempfile::NamedTempFile>,
    draft: Vec<Attachment>,
    changed: bool,
}
impl Files {
    pub fn preview(&mut self, desktop: &Desktop, target: Preview) {
        if SURFACES.with_borrow_mut(|pool| pool.get(&target).is_some()) {
            return;
        }
        if self.waiting.insert(target) && !send(desktop, MediaAction::Preview { target }) {
            self.waiting.remove(&target);
        }
    }
    pub fn suspend(&mut self, desktop: &Desktop, ui: &State) {
        self.close(desktop, ui);
        self.generation = self.generation.wrapping_add(1);
        self.waiting.clear();
        SURFACES.with_borrow_mut(TexturePool::clear);
        ui.set_preview_revision(ui.get_preview_revision().wrapping_add(1));
    }
    pub fn close(&mut self, desktop: &Desktop, ui: &State) {
        self.movie = None;
        if let Some(upload_id) = self.opening.take() {
            send(desktop, MediaAction::Close { upload_id });
        }
        self.forward = None;
        ui.set_viewer(false);
        ui.set_viewing(false);
        ui.set_video(false);
        ui.set_choosing(false);
        ui.set_forwarding(false);
        ui.set_full_image(Image::default());
        ui.set_destinations(ModelRc::default());
        ui.set_progress(0);
    }

    pub fn mute(&self, muted: bool) {
        if let Some(movie) = &self.movie {
            movie.mute(muted);
        }
    }
    pub fn resize(&self, window: &slint::Window) {
        if let Some(movie) = &self.movie {
            movie.resize(window);
        }
    }
    pub fn forward(&mut self, desktop: &Desktop, ui: &State, d: chat::Destination) {
        if let Some(upload_id) = self.opening
            && self.forward.is_none()
            && ui.get_viewing()
        {
            self.ticket = self.ticket.wrapping_add(1);
            if desktop.dispatch(Command::Forward {
                request: self.ticket,
                destination: d,
                upload_id,
                video: ui.get_video(),
            }) {
                self.forward = Some(self.ticket);
                ui.set_forwarding(true);
                self.choosing(ui, false);
            } else {
                fail(ui, "转发队列忙，请稍后重试。");
            }
        }
    }
    pub fn choosing(&self, ui: &State, on: bool) {
        ui.set_choosing(on);
        if let Some(movie) = &self.movie {
            movie.visible(!on);
        }
    }
    pub fn forwarded(&mut self, desktop: &Desktop, ui: &State, request: u32, success: bool) {
        if self.forward == Some(request) {
            self.forward = None;
            ui.set_forwarding(false);
            if success {
                self.close(desktop, ui);
            }
        }
    }
    pub fn update(
        &mut self,
        desktop: &Desktop,
        window: &slint::Window,
        ui: &State,
        event: MediaEvent,
    ) {
        match event {
            MediaEvent::Decoration { key, artwork } => ornaments::accept(key, artwork),
            MediaEvent::Cache { bytes } => {
                ui.set_cache_busy(false);
                ui.set_cache_size(
                    bytes
                        .map(crate::controller::library::size)
                        .unwrap_or_else(|| "无法读取".into())
                        .into(),
                );
            }
            MediaEvent::Ready { enabled, .. } => ui.set_media_ready(enabled),
            MediaEvent::Preview { target, path } => {
                if !self.waiting.remove(&target) {
                    return;
                }
                let Some(image) = path.and_then(|p| Image::load_from_path(&p).ok()) else {
                    return;
                };
                let size = image.size();
                let cost = size.width as usize * size.height as usize * 4;
                if SURFACES.with_borrow_mut(|pool| pool.put(target, cost, image)) {
                    ui.set_preview_revision(ui.get_preview_revision().wrapping_add(1));
                }
            }
            MediaEvent::Loading { upload_id, state } => {
                if self.opening == Some(upload_id) && state.total > 0 {
                    ui.set_progress((state.done.saturating_mul(100) / state.total).min(100) as i32);
                }
            }
            MediaEvent::Open {
                upload_id,
                path,
                video,
                ..
            } => {
                if self.opening != Some(upload_id) {
                    return;
                }
                let Some(path) = path.filter(|p| p.is_absolute()) else {
                    self.close(desktop, ui);
                    return;
                };
                if video {
                    self.movie =
                        crate::movie::Movie::open(window, &path, ui.get_phase() != "offline");
                    if self.movie.is_none() {
                        self.close(desktop, ui);
                        fail(ui, "本机暂不支持播放此视频。");
                        return;
                    }
                } else if let Ok(image) = Image::load_from_path(&path) {
                    ui.set_full_image(image);
                } else {
                    self.close(desktop, ui);
                    fail(ui, "无法读取图片。");
                    return;
                }
                ui.set_video(video);
                ui.set_viewing(true);
            }
            MediaEvent::Done {
                request,
                success,
                attachment,
                ..
            } => {
                if self.pending.as_deref() != Some(request.as_str()) {
                    return;
                }
                self.pending = None;
                #[cfg(any(windows, target_os = "macos"))]
                {
                    self.pasted = None;
                }
                ui.set_uploading(false);
                ui.set_avatar_busy(false);
                if success && let Some(file) = attachment {
                    self.add(ui, file)
                }
            }
        }
    }
    fn add(&mut self, ui: &State, item: Attachment) {
        if self.draft.len() >= 4 || self.draft.contains(&item) {
            fail(ui, "附件重复或已达到 4 个。");
            return;
        }
        self.changed = true;
        self.draft.push(item);
        ui.set_files(tiles(&self.draft));
        ui.set_message("".into());
    }
    pub fn reset(&mut self, desktop: &Desktop, ui: &State) {
        if ui.get_uploading() {
            self.cancel(desktop, ui);
        }
        self.draft.clear();
        self.changed = false;
        ui.set_files(ModelRc::default());
    }
    pub fn edit(&mut self, ui: &State, parts: &[Attachment]) {
        self.draft = parts.to_vec();
        ui.set_files(tiles(parts));
    }
    pub fn take_draft(&mut self) -> (Vec<Attachment>, bool) {
        (std::mem::take(&mut self.draft), self.changed)
    }
    pub fn restore_draft(&mut self, ui: &State, (items, changed): (Vec<Attachment>, bool)) {
        self.draft = items;
        self.changed = changed;
        ui.set_files(tiles(&self.draft));
    }
    pub fn parts(&self) -> Option<Vec<Attachment>> {
        self.changed.then(|| self.draft.clone())
    }
    fn cancel(&mut self, desktop: &Desktop, ui: &State) {
        if let Some(request) = self.pending.take() {
            send(desktop, MediaAction::Cancel { request });
        }
        #[cfg(any(windows, target_os = "macos"))]
        {
            self.pasted = None;
        }
        ui.set_uploading(false);
        ui.set_avatar_busy(false);
    }
    pub fn start(
        &mut self,
        desktop: &Desktop,
        ui: &State,
        kind: &str,
        path: Option<PathBuf>,
        channel: Option<&chat::Channel>,
    ) {
        if self.pending.is_some() || !ui.get_media_ready() {
            return;
        }
        let request = chat::nonce();
        let avatar = kind == "avatar";
        let action = if avatar {
            if !ui.get_can_avatar() {
                return;
            }
            MediaAction::Avatar {
                request: request.clone(),
                path,
            }
        } else {
            let (Some(path), Some(channel)) = (path, channel) else {
                return;
            };
            if !ui.get_allow_file() {
                return;
            }
            MediaAction::Attach {
                request: request.clone(),
                channel: channel.id,
                instance: channel.instance.clone(),
                path,
                video: kind == "video",
                info: None,
            }
        };
        if send(desktop, action) {
            self.pending = Some(request);
            ui.set_uploading(!avatar);
            ui.set_avatar_busy(avatar);
            ui.set_message("".into());
        } else {
            fail(ui, "上传队列忙，请稍后重试。")
        }
    }
    pub fn action(&mut self, desktop: &Desktop, ui: &State, action: &str, value: &str) {
        match action {
            "clear-cache" | "cache" => {
                if !ui.get_cache_busy()
                    && send(
                        desktop,
                        MediaAction::Cache {
                            clear: action == "clear-cache",
                        },
                    )
                {
                    ui.set_cache_busy(true);
                }
            }
            "cancel" => self.cancel(desktop, ui),
            "clear-avatar" => self.start(desktop, ui, "avatar", None, None),
            "close" => self.close(desktop, ui),
            "back" => self.choosing(ui, false),
            "play" => {
                if let Some(movie) = &self.movie {
                    movie.toggle();
                }
            }
            "open" => {
                self.close(desktop, ui);
                if let Some(Preview::Image(upload_id) | Preview::Video(upload_id)) = parse(value)
                    && send(desktop, MediaAction::Open { upload_id })
                {
                    self.opening = Some(upload_id);
                    ui.set_error(false);
                    ui.set_message("".into());
                    ui.set_viewer(true);
                }
            }
            "remove" if !ui.get_pending() => {
                if let Ok(n) = value.parse::<usize>()
                    && n < self.draft.len()
                {
                    self.draft.remove(n);
                    self.changed = true;
                    ui.set_files(tiles(&self.draft));
                }
            }
            _ => (),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;
    #[test]
    fn only_local_ids_can_trigger_fetches() {
        for key in [
            "file:///example",
            "https://outside.invalid",
            "avatar/0",
            "image/-1",
            "video/12/34",
            "other/3",
        ] {
            assert!(parse(key).is_none());
        }
        let list = tiles(&[
            Attachment::Image {
                upload_id: i64::MAX,
            },
            Attachment::ExternalVideo {
                url: "https://outside.invalid/video".into(),
            },
        ]);
        assert_eq!(
            parse(&list.row_data(0).unwrap().key),
            Some(Preview::Image(i64::MAX))
        );
        let external = list.row_data(1).unwrap();
        assert!(external.key.is_empty() && external.video && !external.url.is_empty());
    }
}
