//! A single local draft, owned by the profile or channel editor until confirmation.
use super::{Controller, with_app};
use crate::{Crop, State};
use rble_desktop::{AvatarDraft, Command, MediaAction, chat};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};
use std::{path::PathBuf, sync::Mutex};

pub(super) struct Selection {
    request: String,
    context: (i64, u64),
    instance: Option<String>,
    draft: Option<Box<AvatarDraft>>,
}

impl Selection {
    pub(super) fn channel(&self) -> bool {
        self.instance.is_some()
    }
}

type Preview = (Box<AvatarDraft>, SharedPixelBuffer<Rgba8Pixel>);

fn decode(path: PathBuf) -> Result<Preview, &'static str> {
    // A cancelled, large decode may still be winding down.
    static READING: Mutex<()> = Mutex::new(());
    let _guard = READING
        .try_lock()
        .map_err(|_| "正在读取上张图片，请稍后重试。")?;
    let draft = AvatarDraft::open(&path)
        .map_err(|_| "无法读取头像，请选择 32 MB 以内的 JPEG、PNG 或 WebP 图片。")?;
    let source = draft.source();
    let image = source
        .thumbnail(source.width().min(1280), source.height().min(1280))
        .into_rgba8();
    let pixels = SharedPixelBuffer::clone_from_slice(image.as_raw(), image.width(), image.height());
    Ok((Box::new(draft), pixels))
}

impl Controller {
    fn crop_ui(&self, channel: bool) -> Option<Crop<'_>> {
        Some(if channel {
            self.admin.as_ref()?.global::<Crop>()
        } else {
            self.window.global::<Crop>()
        })
    }

    fn crop_error(&self, channel: bool, message: &str) {
        if channel {
            self.admin_error(message);
        } else {
            self.update_error(message);
        }
    }

    fn take_crop(&mut self) -> Option<Selection> {
        let crop = self.crop.take()?;
        if let Some(ui) = self.crop_ui(crop.channel()) {
            ui.set_active(false);
            ui.set_picture(Image::default());
        }
        Some(crop)
    }

    pub(super) fn cancel_crop(&mut self) {
        self.take_crop();
    }

    pub(super) fn begin_crop(&mut self, channel: bool, context: (i64, u64), path: PathBuf) {
        if self.crop.is_some() {
            return self.crop_error(channel, "请先完成另一个窗口的头像裁切。");
        }
        let instance = if channel {
            let Some(c) = &self.channel else { return };
            Some(c.instance.clone())
        } else {
            None
        };
        let Some(ui) = self.crop_ui(channel) else {
            return;
        };
        ui.on_cancel(|| with_app(Controller::cancel_crop));
        ui.on_confirm(|x, y, zoom| with_app(|c| c.confirm_crop(x, y, zoom)));
        ui.set_active(true);
        let request = chat::nonce();
        self.crop = Some(Selection {
            request: request.clone(),
            context,
            instance,
            draft: None,
        });
        if std::thread::Builder::new()
            .name("rble-avatar".into())
            .spawn(move || {
                let result = decode(path);
                let _ = slint::invoke_from_event_loop(move || {
                    with_app(|c| {
                        c.crop_loaded(request, result);
                    })
                });
            })
            .is_err()
        {
            self.cancel_crop();
            self.crop_error(channel, "暂时无法读取图片，请重试。");
        }
    }

    fn crop_loaded(&mut self, request: String, result: Result<Preview, &'static str>) {
        let Some(current) = self.crop.as_mut().filter(|s| s.request == request) else {
            return;
        };
        let channel = current.channel();
        match result {
            Ok((draft, pixels)) => {
                let source = draft.source();
                let aspect = source.width() as f32 / source.height() as f32;
                current.draft = Some(draft);
                if let Some(ui) = self.crop_ui(channel) {
                    ui.set_aspect(aspect);
                    ui.set_picture(Image::from_rgba8(pixels));
                }
            }
            Err(reason) => {
                self.cancel_crop();
                self.crop_error(channel, reason);
            }
        }
    }

    fn confirm_crop(&mut self, x: f32, y: f32, zoom: f32) {
        let Some(c) = self.take_crop() else { return };
        let channel = c.channel();
        let Some(draft) = c.draft else { return };
        let kind = if channel { "channel-icon" } else { "avatar" };
        if self.selection(kind) != Some(c.context)
            || channel && self.channel.as_ref().map(|c| &c.instance) != c.instance.as_ref()
        {
            return self.crop_error(channel, "当前资料或频道已变更，请重新选择头像。");
        }
        let draft = Box::new(draft.select(x, y, zoom));
        if let Some(instance) = c.instance {
            let Some(window) = &self.admin else { return };
            let request = chat::nonce();
            let action = MediaAction::Crop {
                request: request.clone(),
                instance: Some(instance.clone()),
                draft,
            };
            if self.desktop.dispatch(Command::Media {
                action: Box::new(action),
            }) {
                self.icon_upload = Some((request, instance));
                window.global::<State>().set_channel_icon_busy(true);
            } else {
                self.admin_error("当前有其他上传任务，请稍后重试。");
            }
        } else {
            self.files
                .start_avatar(&self.desktop, &self.window.global::<State>(), draft);
        }
    }
}
