//! Local file preparation and verified, bounded previews. The relay and the
//! account API are never in the media byte path. All decoding runs off audio.
mod cache;
mod video;
pub use cache::{Opened, Preview, PreviewStore};
pub use video::VideoInfo;

use crate::{
    Error, Result, Session,
    upload::{Encoded, Media, Purpose},
};
use image::{
    DynamicImage, GenericImageView, ImageDecoder, ImageFormat, ImageReader, Limits,
    codecs::jpeg::JpegEncoder, imageops::FilterType,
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

fn fit(picture: &DynamicImage, edge: u32) -> DynamicImage {
    if picture.width().max(picture.height()) <= edge {
        picture.clone()
    } else {
        picture.resize(edge, edge, FilterType::Triangle)
    }
}

fn encode(image: &DynamicImage, path: PathBuf, jpeg: bool, max_bytes: u64) -> Result<Encoded> {
    let mut file = File::create(&path)?;
    let format = if jpeg {
        JpegEncoder::new_with_quality(&mut file, 90)
            .encode_image(&image.to_rgb8())
            .map_err(|_| invalid())?;
        ImageFormat::Jpeg
    } else {
        DynamicImage::ImageRgba8(image.to_rgba8())
            .write_to(&mut file, ImageFormat::WebP)
            .map_err(|_| invalid())?;
        ImageFormat::WebP
    };
    if file.metadata()?.len() > max_bytes {
        return Err(invalid());
    }
    Ok(Encoded {
        path,
        mime: format.to_mime_type().into(),
        width: image.width(),
        height: image.height(),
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

fn prepare(path: &Path, avatar: bool) -> Result<Picture> {
    let file = File::open(path)?;
    let info = file.metadata()?;
    if !info.is_file() || !(1..=32 * MIB).contains(&info.len()) {
        return Err(invalid());
    }
    let picture = decode(BufReader::new(file), None)?;
    let dir = workspace(path)?;
    let (main, preview) = if avatar {
        let (w, h) = picture.dimensions();
        let side = w.min(h);
        let square = picture.crop_imm((w - side) / 2, (h - side) / 2, side, side);
        (
            encode(
                &fit(&square, 512),
                dir.path().join("avatar.webp"),
                false,
                4 * MIB,
            )?,
            None,
        )
    } else {
        // Re-encoding after applying orientation strips geotags, embedded
        // profiles and thumbnails rather than forwarding the original file.
        let picture = if picture.width().max(picture.height()) > 4096 {
            fit(&picture, 4096)
        } else {
            picture
        };
        let jpeg = !picture.color().has_alpha();
        let main = encode(&picture, dir.path().join("primary"), jpeg, 24 * MIB)?;
        let small = encode(
            &fit(&picture, 480),
            dir.path().join("thumbnail.webp"),
            false,
            2 * MIB,
        )?;
        (main, Some(small))
    };
    Ok(Picture {
        _directory: dir,
        main,
        preview,
    })
}

impl Session {
    /// Picked paths come only from the local file chooser. A fetched message
    /// cannot trigger a read of a device path.
    pub async fn upload_picture(&self, path: PathBuf, channel: Option<String>) -> Result<Media> {
        let avatar = channel.is_none();
        let picture = tokio::task::spawn_blocking(move || prepare(&path, avatar))
            .await
            .map_err(|_| invalid())??;
        self.upload(
            if avatar {
                Purpose::Avatar
            } else {
                Purpose::Image
            },
            channel,
            picture.main,
            picture.preview,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let face = prepare(&source, true).unwrap();
        assert_eq!((face.main.width, face.main.height), (512, 512));
        assert_eq!(face.main.mime, "image/webp");
        assert!(face.preview.is_none());
        let file = File::open(&face.main.path).unwrap();
        let decoded = decode(BufReader::new(file), None).unwrap();
        assert_eq!(decoded.to_rgb8().get_pixel(0, 0).0, [40, 150, 75]);
        let saved = face.main.path.clone();
        drop(face);
        assert!(!saved.exists());
        let image = prepare(&source, false).unwrap();
        let preview = image.preview.unwrap();
        assert_eq!((preview.width, preview.height), (480, 320));
        assert_eq!(preview.mime, "image/webp");
        assert_eq!(image.main.mime, "image/jpeg");
    }

    #[test]
    fn rejects_corrupt_oversized_and_unrecognized_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("not-a-picture.jpg");
        std::fs::write(&file, b"GIF89a").unwrap();
        assert!(prepare(&file, true).is_err());
        File::create(&file).unwrap().set_len(32 * MIB + 1).unwrap();
        assert!(prepare(&file, false).is_err());
        assert!(prepare(dir.path(), true).is_err());
    }
}
