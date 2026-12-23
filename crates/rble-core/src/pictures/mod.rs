//! Local file preparation and verified, bounded previews. The relay and the
//! account API are never in the media byte path. All decoding runs off audio.
mod cache;

mod slices;
pub use slices::{FixedRegions, SliceGrid, frame_insets};
mod cosmetic;
pub use cosmetic::ImportedCosmetic;
pub use rble_protocol::bubble::{BubbleTextBox, bubble_layout};
mod video;
pub(crate) use cache::Renders;
pub use cache::{
    Artwork, Decoration, DecorationKey, Motion, Opened, Preview, PreviewStore, ResourceFeed,
    ResourcePack,
};
pub use video::VideoInfo;

use crate::{
    Error, Result, Session,
    upload::{Encoded, Media, Purpose},
};
use image::{
    DynamicImage, GenericImageView, ImageDecoder, ImageFormat, ImageReader, Limits,
    imageops::FilterType,
};
use std::{
    fs::File,
    io::{BufReader, Seek},
    path::{Path, PathBuf},
};
use tempfile::TempDir;

const MIB: u64 = 1024 * 1024;
fn invalid() -> Error {
    Error::Api(400, "invalid_picture".into())
}

/// An encoded image is still untrusted even when authenticated by its hash.
fn decode<R: std::io::BufRead + Seek>(
    input: R,
    expected: Option<&crate::upload::FileMeta>,
) -> Result<DynamicImage> {
    let mut reader = ImageReader::new(input).with_guessed_format()?;
    let format = reader.format().ok_or_else(invalid)?;
    if !matches!(
        format,
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP
    ) {
        return Err(invalid());
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * MIB);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|_| invalid())?;
    let (w, h) = decoder.dimensions();
    if w == 0
        || h == 0
        || u64::from(w) * u64::from(h) > 24_000_000
        || decoder.total_bytes() > 96 * MIB
        || expected
            .is_some_and(|m| (w, h) != (m.width, m.height) || m.mime != format.to_mime_type())
    {
        return Err(invalid());
    }
    let orientation = decoder.orientation().map_err(|_| invalid())?;
    let mut picture = DynamicImage::from_decoder(decoder).map_err(|_| invalid())?;
    picture.apply_orientation(orientation);
    Ok(picture)
}

fn fit(picture: DynamicImage, edge: u32) -> DynamicImage {
    if picture.width().max(picture.height()) <= edge {
        picture
    } else {
        picture.resize(edge, edge, FilterType::Triangle)
    }
}

// All published stills, including posters and transparent images, go through
// the same deterministic encoder. No source metadata enters the bitstream.
const PHOTO_EDGE: u32 = 2560;
const WEBP_QUALITY: f32 = 72.0;
fn encode(image: &DynamicImage, path: PathBuf, max_bytes: u64) -> Result<Encoded> {
    let (width, height) = image.dimensions();
    // Reuse the decoded buffer for the common RGB8 and RGBA8 cases.
    let converted;
    let encoder = match image {
        DynamicImage::ImageRgb8(rgb) => webp::Encoder::from_rgb(rgb, width, height),
        DynamicImage::ImageRgba8(rgba) => webp::Encoder::from_rgba(rgba, width, height),
        _ => {
            converted = image.to_rgba8();
            webp::Encoder::from_rgba(&converted, width, height)
        }
    };
    let bytes = encoder
        .encode_simple(false, WEBP_QUALITY)
        .map_err(|_| invalid())?;
    if bytes.is_empty() || bytes.len() as u64 > max_bytes {
        return Err(invalid());
    }
    std::fs::write(&path, &*bytes)?;
    Ok(Encoded {
        path,
        mime: ImageFormat::WebP.to_mime_type().into(),
        width,
        height,
        duration_ms: 0,
    })
}

struct Picture {
    _directory: TempDir,
    main: Encoded,
    preview: Option<Encoded>,
}

// Mobile pickers always copy into a private, per-selection cache folder.
// Android has no globally writable temp directory and process-wide TMPDIR
// changes are unsafe once audio and networking threads have started.
fn workspace(_path: &Path) -> Result<TempDir> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    return Ok(tempfile::tempdir_in(_path.parent().ok_or(Error::Cache)?)?);
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    Ok(tempfile::tempdir()?)
}

fn open_picture(path: &Path) -> Result<DynamicImage> {
    let file = File::open(path)?;
    let info = file.metadata()?;
    if !info.is_file() || !(1..=32 * MIB).contains(&info.len()) {
        return Err(invalid());
    }
    decode(BufReader::new(file), None)
}

fn prepare(path: &Path, purpose: Purpose) -> Result<Picture> {
    prepare_image(open_picture(path)?, workspace(path)?, purpose, None)
}

/// Keep the oriented source until confirmation. Reopening the selected path
/// could upload a different image if another application replaced the file.
pub struct AvatarDraft {
    source: DynamicImage,
    square: Option<(u32, u32, u32)>,
}

impl AvatarDraft {
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self {
            source: open_picture(path)?,
            square: None,
        })
    }

    pub fn source(&self) -> &DynamicImage {
        &self.source
    }

    /// Relative center on the oriented source. Zoom 1 fits the shorter edge.
    #[must_use]
    pub fn select(mut self, x: f32, y: f32, zoom: f32) -> Self {
        let (w, h) = self.source.dimensions();
        let side = ((w.min(h) as f32 / zoom.clamp(1., 6.)).round() as u32).max(1);
        let start = |center: f32, length: u32| {
            ((center * length as f32 - side as f32 / 2.).round() as u32).min(length - side)
        };
        self.square = Some((start(x, w), start(y, h), side));
        self
    }
}

fn prepare_image(
    picture: DynamicImage,
    dir: TempDir,
    purpose: Purpose,
    square: Option<(u32, u32, u32)>,
) -> Result<Picture> {
    let (main, preview) = if matches!(
        purpose,
        Purpose::Avatar | Purpose::ProfileCover | Purpose::ChannelIcon
    ) {
        let (w, h) = picture.dimensions();
        // Crop the oriented input in place, before allocating the much smaller
        // output. A 5:2 cover must never go through the square avatar crop.
        let (crop, edge) = if purpose == Purpose::ProfileCover {
            let cw = w.min(h.saturating_mul(5) / 2);
            let ch = h.min((w.saturating_mul(2) / 5).max(1));
            (picture.view((w - cw) / 2, (h - ch) / 2, cw, ch), 1280)
        } else {
            let (x, y, side) = square.unwrap_or_else(|| {
                let side = w.min(h);
                ((w - side) / 2, (h - side) / 2, side)
            });
            (picture.view(x, y, side, side), 512)
        };
        let (cw, ch) = crop.dimensions();
        let width = cw.min(edge);
        let height =
            ((u64::from(ch) * u64::from(width) + u64::from(cw / 2)) / u64::from(cw)).max(1) as u32;
        let output = DynamicImage::ImageRgba8(image::imageops::resize(
            &*crop,
            width,
            height,
            FilterType::Triangle,
        ));
        drop(picture);
        (
            encode(&output, dir.path().join("profile.webp"), 4 * MIB)?,
            None,
        )
    } else if purpose == Purpose::Image {
        // Re-encoding after applying orientation strips geotags, embedded
        // profiles and thumbnails rather than forwarding the original file.
        let picture = fit(picture, PHOTO_EDGE);
        let main = encode(&picture, dir.path().join("primary.webp"), 24 * MIB)?;
        let small = encode(
            &fit(picture, 480),
            dir.path().join("thumbnail.webp"),
            2 * MIB,
        )?;
        (main, Some(small))
    } else {
        return Err(invalid());
    };
    Ok(Picture {
        _directory: dir,
        main,
        preview,
    })
}

/// Desktop clipboard pixels are already decoded. Produce the same two WebPs
/// as file selection, without an intermediate lossless file or a second decode.
/// Only the small, owned transfer handles cross the UI thread.
pub struct PastedPhoto(Picture);

impl PastedPhoto {
    pub fn prepare(image: DynamicImage) -> Result<Self> {
        let (w, h) = image.dimensions();
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 24_000_000 {
            return Err(invalid());
        }
        Ok(Self(prepare_image(
            image,
            tempfile::tempdir()?,
            Purpose::Image,
            None,
        )?))
    }
}

impl Session {
    pub async fn upload_cropped_avatar(
        &self,
        draft: AvatarDraft,
        instance: Option<String>,
    ) -> Result<Media> {
        let purpose = if instance.is_some() {
            Purpose::ChannelIcon
        } else {
            Purpose::Avatar
        };
        let picture = tokio::task::spawn_blocking(move || {
            prepare_image(draft.source, tempfile::tempdir()?, purpose, draft.square)
        })
        .await
        .map_err(|_| invalid())??;
        self.upload_still(picture, purpose, instance).await
    }

    /// Picked paths come only from the local file chooser. A fetched message
    /// cannot trigger a read of a device path.
    pub async fn upload_picture(&self, path: PathBuf, channel: Option<String>) -> Result<Media> {
        let purpose = if channel.is_none() {
            Purpose::Avatar
        } else {
            Purpose::Image
        };
        self.upload_photo(path, purpose, channel).await
    }

    pub async fn upload_cover(&self, path: PathBuf) -> Result<Media> {
        self.upload_photo(path, Purpose::ProfileCover, None).await
    }

    pub async fn upload_channel_icon(&self, path: PathBuf, instance: String) -> Result<Media> {
        self.upload_photo(path, Purpose::ChannelIcon, Some(instance))
            .await
    }

    async fn upload_photo(
        &self,
        path: PathBuf,
        purpose: Purpose,
        channel: Option<String>,
    ) -> Result<Media> {
        let picture = tokio::task::spawn_blocking(move || prepare(&path, purpose))
            .await
            .map_err(|_| invalid())??;
        self.upload_still(picture, purpose, channel).await
    }

    pub async fn upload_paste(&self, photo: PastedPhoto, channel: String) -> Result<Media> {
        self.upload_still(photo.0, Purpose::Image, Some(channel))
            .await
    }

    async fn upload_still(
        &self,
        picture: Picture,
        purpose: Purpose,
        channel: Option<String>,
    ) -> Result<Media> {
        self.upload_prepared(purpose, channel, picture.main, picture.preview)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn avatar_preview_and_upload_share_the_same_oriented_pixels() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("avatar.png");
        image::RgbaImage::from_fn(120, 80, |x, y| {
            image::Rgba([50, 150, 210, if x >= 80 && y < 40 { 255 } else { 0 }])
        })
        .save(&path)
        .unwrap();
        let draft = AvatarDraft::open(&path).unwrap().select(1., 0., 2.);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(draft.square, Some((80, 0, 40)));
        let face = prepare_image(draft.source, tmp, Purpose::ChannelIcon, draft.square).unwrap();
        assert_eq!((face.main.width, face.main.height), (40, 40));
        let pixels = image::open(face.main.path).unwrap().into_rgba8();
        assert!(pixels.pixels().all(|p| p[3] == 255));
    }

    #[test]
    fn avatars_center_crop_and_photos_get_a_small_static_webp() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("image.bin");
        let mut raw = image::RgbImage::new(960, 640);
        for (x, _, p) in raw.enumerate_pixels_mut() {
            *p = if (160..800).contains(&x) {
                image::Rgb([40, 150, 75])
            } else {
                image::Rgb([250, 0, 0])
            };
        }
        raw.save_with_format(&source, ImageFormat::Png).unwrap();
        let face = prepare(&source, Purpose::Avatar).unwrap();
        assert_eq!((face.main.width, face.main.height), (512, 512));
        assert_eq!(face.main.mime, "image/webp");
        assert!(face.preview.is_none());
        let file = File::open(&face.main.path).unwrap();
        let decoded = decode(BufReader::new(file), None).unwrap();
        let color = decoded.to_rgb8().get_pixel(4, 4).0;
        assert!(
            color
                .into_iter()
                .zip([40, 150, 75])
                .all(|(a, b)| a.abs_diff(b) <= 5)
        );
        let saved = face.main.path.clone();
        drop(face);
        assert!(!saved.exists());
        let banner = prepare(&source, Purpose::ProfileCover).unwrap();
        assert_eq!((banner.main.width, banner.main.height), (960, 384));
        assert_eq!(banner.main.mime, "image/webp");
        assert!(banner.preview.is_none());
        let image = prepare(&source, Purpose::Image).unwrap();
        let preview = image.preview.unwrap();
        assert_eq!((preview.width, preview.height), (480, 320));
        assert_eq!(preview.mime, "image/webp");
        assert_eq!(image.main.mime, "image/webp");
        for output in [&image.main, &preview] {
            let bytes = std::fs::read(&output.path).unwrap();
            assert_eq!(&bytes[8..16], b"WEBPVP8 ");
            assert!(!bytes.windows(4).any(|window| window == b"EXIF"));
        }
    }

    #[test]
    fn transparent_photos_keep_alpha_are_bounded_and_can_be_deduplicated() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("transparent.png");
        let raw = image::RgbaImage::from_fn(3200, 400, |x, y| {
            image::Rgba([(x * 7) as u8, y as u8, 150, if x < 1600 { 50 } else { 255 }])
        });
        raw.save(&source).unwrap();
        let original = std::fs::read(&source).unwrap();
        let first = prepare(&source, Purpose::Image).unwrap();
        let repeated = prepare(&source, Purpose::Image).unwrap();
        let pasted = PastedPhoto::prepare(DynamicImage::ImageRgba8(raw)).unwrap();
        for (picked, copied) in [
            (&first.main, &pasted.0.main),
            (
                first.preview.as_ref().unwrap(),
                pasted.0.preview.as_ref().unwrap(),
            ),
        ] {
            assert_eq!(
                std::fs::read(&picked.path).unwrap(),
                std::fs::read(&copied.path).unwrap()
            );
        }
        let temp = pasted.0.main.path.clone();
        drop(pasted);
        assert!(!temp.exists());
        assert_eq!(std::fs::read(&source).unwrap(), original);
        assert_eq!((first.main.width, first.main.height), (2560, 320));
        let bytes = std::fs::read(first.main.path).unwrap();
        assert_eq!(bytes, std::fs::read(repeated.main.path).unwrap());
        assert!(bytes.windows(4).any(|s| s == b"VP8 "));
        let image = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(image.get_pixel(200, 24)[3], 50);
        assert_eq!(image.get_pixel(2200, 24)[3], 255);
    }

    #[test]
    fn rejects_corrupt_oversized_and_unrecognized_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("not-a-picture.jpg");
        std::fs::write(&file, b"GIF89a").unwrap();
        assert!(prepare(&file, Purpose::Avatar).is_err());
        File::create(&file).unwrap().set_len(32 * MIB + 1).unwrap();
        assert!(prepare(&file, Purpose::Image).is_err());
        assert!(prepare(dir.path(), Purpose::Avatar).is_err());
    }
}
