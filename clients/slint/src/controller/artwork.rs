//! Theme decoding runs outside the UI and audio loops. A hidden window
//! keeps paths, so restoring it needs no network and no resident textures.
use super::{Controller, with_app};
use crate::State;
use rble_desktop::Appearance;
use slint::{ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy)]
enum Layer {
    Background,
    Banner,
    Motion,
}

pub(crate) fn decode(path: &Path) -> Option<image::RgbaImage> {
    let mut reader = image::ImageReader::open(path).ok()?;
    reader.set_format(image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    Some(reader.decode().ok()?.into_rgba8())
}

fn read(path: &Path) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let picture = decode(path)?;
    Some(SharedPixelBuffer::clone_from_slice(
        picture.as_raw(),
        picture.width(),
        picture.height(),
    ))
}

#[derive(Default)]
pub(super) struct Artwork {
    value: Appearance,
}

pub(super) fn icon(theme: &Appearance) -> (Image, Vec<u8>) {
    let custom = theme.custom_icon.as_ref().and_then(|p| {
        std::fs::symlink_metadata(p)
            .ok()
            .filter(|m| m.is_file() && m.len() <= 512 * 1024)?;
        std::fs::read(p).ok()
    });
    let bytes = custom.unwrap_or_else(|| match theme.preset_icon_id.as_str() {
        "mint" => include_bytes!("../../../assets/mint.png").to_vec(),
        "sunset" => include_bytes!("../../../assets/sunset.png").to_vec(),
        _ => Vec::new(),
    });
    if !bytes.is_empty()
        && let Ok(image) = Image::load_from_data(&bytes, Some("png"))
    {
        return (image, bytes);
    }
    (
        Image::load_from_svg_data(include_bytes!("../../../assets/rble.svg")).unwrap_or_default(),
        Vec::new(),
    )
}

impl Artwork {
    fn file(&self, layer: Layer) -> Option<&PathBuf> {
        match layer {
            Layer::Background => self.value.background.as_ref(),
            Layer::Banner => self.value.splash.as_ref(),
            Layer::Motion => self.value.motion.as_ref().map(|m| &m.path),
        }
    }
    fn clear(ui: &State<'_>, layer: Layer) {
        match layer {
            Layer::Background => ui.set_theme_static(Image::default()),
            Layer::Banner => ui.set_theme_banner(Image::default()),
            Layer::Motion => {
                ui.set_theme_times(ModelRc::default());
                ui.set_theme_sheet(Image::default());
            }
        }
    }
    pub(super) fn suspend(&self, ui: &State<'_>) {
        for layer in [Layer::Motion, Layer::Background, Layer::Banner] {
            Self::clear(ui, layer);
        }
    }
    pub(super) fn restore(&self) {
        for layer in [Layer::Background, Layer::Banner, Layer::Motion] {
            self.request(layer);
        }
    }
    fn request(&self, layer: Layer) {
        let Some(path) = self.file(layer).cloned() else {
            return;
        };
        let _ = std::thread::Builder::new()
            .name("rble-theme".into())
            .spawn(move || {
                let Some(pixels) = read(&path) else {
                    return;
                };
                let _ = slint::invoke_from_event_loop(move || {
                    with_app(|app| {
                        if !app.visible || app.artwork.file(layer) != Some(&path) {
                            return;
                        }
                        let ui = app.window.global::<State>();
                        let image = Image::from_rgba8(pixels);
                        match layer {
                            Layer::Background => ui.set_theme_static(image),
                            Layer::Banner => ui.set_theme_banner(image),
                            Layer::Motion => {
                                if let Some(m) = &app.artwork.value.motion {
                                    ui.set_theme_sheet(image);
                                    ui.set_theme_frame_width(m.width as i32);
                                    ui.set_theme_frame_height(m.height as i32);
                                    ui.set_theme_columns(m.columns as i32);
                                    ui.set_theme_times(ModelRc::new(VecModel::from(
                                        m.delays.iter().map(|v| *v as i32).collect::<Vec<_>>(),
                                    )));
                                }
                            }
                        }
                    })
                });
            });
    }
}

impl Controller {
    pub(super) fn appearance(&mut self, theme: Appearance) {
        let ui = self.window.global::<State>();
        let next = Artwork { value: theme };
        let old = std::mem::replace(&mut self.artwork, next);
        for layer in [Layer::Background, Layer::Banner, Layer::Motion] {
            if old.file(layer) != self.artwork.file(layer) {
                Artwork::clear(&ui, layer);
                if self.visible {
                    self.artwork.request(layer);
                }
            }
        }
        let next = &self.artwork.value;
        if next.custom_icon != old.value.custom_icon
            || next.preset_icon_id != old.value.preset_icon_id
        {
            let (image, _bytes) = icon(next);
            self.tray.set_bird(image.clone());
            #[cfg(windows)]
            crate::presentation::brand(
                self.window.window(),
                (!_bytes.is_empty()).then_some(&image),
            );
            ui.set_brand(image);
            #[cfg(target_os = "macos")]
            {
                unsafe extern "C" {
                    fn rble_dock_icon(bytes: *const u8, len: usize);
                }
                // SAFETY: called from Slint on the main thread, NSData makes a copy.
                unsafe {
                    rble_dock_icon(_bytes.as_ptr(), _bytes.len());
                }
            }
        }
        super::apply_appearance(&ui, next.clone());
        self.sync_admin_media();
    }
}
