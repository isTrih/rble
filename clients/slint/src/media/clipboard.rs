//! Read only after an explicit paste in a writable chat. Text, HTML, path
//! strings and remote URLs are never interpreted as pictures or file paths.
use crate::controller::with_app;
use image::{DynamicImage, ImageDecoder, ImageReader, Limits};
use rble_desktop::PastedPhoto;
use std::{
    io::Cursor,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

#[cfg(target_os = "macos")]
#[path = "clipboard/macos.rs"]
mod platform;
#[cfg(windows)]
#[path = "clipboard/windows.rs"]
mod platform;

pub enum Paste {
    Photo(Box<PastedPhoto>),
    Files(Vec<PathBuf>),
}
type Result<T> = std::result::Result<T, &'static str>;
const CHANGED: &str = "剪贴板内容已改变，请重新粘贴。";
const UNREADABLE: &str = "无法读取剪贴板中的图片，请重新复制或选择图片文件。";
const LARGE: &str = "剪贴板图片超过 2400 万像素或解码内存上限，请裁剪后再试。";
const BUSY: &str = "剪贴板正忙，请稍后再粘贴。";
const MAX_BYTES: usize = 128 * 1024 * 1024;

fn from_files(paths: Vec<PathBuf>) -> Result<Paste> {
    if paths.len() > 4 {
        return Err("每条消息最多可以粘贴 4 张图片。");
    }
    if paths.is_empty() {
        return Err(UNREADABLE);
    }
    for path in &paths {
        #[cfg(windows)]
        if !matches!(path.components().next(), Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
        {
            return Err(UNREADABLE);
        }
        if !path.is_absolute()
            || !path.extension().and_then(|s| s.to_str()).is_some_and(|s| {
                ["jpg", "jpeg", "png", "webp"]
                    .iter()
                    .any(|ext| s.eq_ignore_ascii_case(ext))
            })
            || !path.symlink_metadata().is_ok_and(|m| m.is_file())
        {
            return Err("只支持粘贴本机的 PNG、JPEG 或 WebP 图片文件。");
        }
    }
    Ok(Paste::Files(paths))
}

fn pixels(mut decoder: impl ImageDecoder) -> Result<DynamicImage> {
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 {
        return Err(UNREADABLE);
    }
    if u64::from(w) * u64::from(h) > 24_000_000
        || w.max(h) > 32_768
        || decoder.total_bytes() > 96 * 1024 * 1024
    {
        return Err(LARGE);
    }
    let orientation = decoder.orientation().map_err(|_| UNREADABLE)?;
    let mut img = DynamicImage::from_decoder(decoder).map_err(|_| UNREADABLE)?;
    img.apply_orientation(orientation);
    Ok(img)
}

#[cfg(any(windows, test))]
fn decode_dib(bytes: &mut [u8]) -> Result<DynamicImage> {
    // A packed V4/V5 DIB carries its BI_BITFIELDS masks *inside* the header.
    // image 0.25.10 skips an extra 12 bytes for these two header versions.
    // Present their identical 56-byte V3 prefix next to the pixel array.
    // Only a header is moved, never the pixels or the system clipboard.
    let mut start = 0;
    if bytes.len() >= 108 {
        let header = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
        if matches!(header, 108 | 124)
            && header <= bytes.len()
            && bytes[16..20] == 3u32.to_le_bytes()
            && bytes[32..36] == [0; 4]
        {
            start = header - 56;
            bytes.copy_within(0..56, start);
            bytes[start..start + 4].copy_from_slice(&56u32.to_le_bytes());
        }
    }
    let decoder =
        image::codecs::bmp::BmpDecoder::new_without_file_header(Cursor::new(&bytes[start..]))
            .map_err(|_| UNREADABLE)?;
    pixels(decoder)
}

fn decode(bytes: &[u8]) -> Result<DynamicImage> {
    if bytes.len() > MAX_BYTES {
        return Err(LARGE);
    }
    let input = Cursor::new(bytes);
    let mut reader = ImageReader::new(input)
        .with_guessed_format()
        .map_err(|_| UNREADABLE)?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_BYTES as u64);
    limits.max_image_width = Some(32_768);
    limits.max_image_height = Some(32_768);
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(|e| match e {
        image::ImageError::Limits(_) => LARGE,
        _ => UNREADABLE,
    })?;
    pixels(decoder)
}

fn prepare(img: DynamicImage) -> Result<Paste> {
    PastedPhoto::prepare(img)
        .map(|photo| Paste::Photo(Box::new(photo)))
        .map_err(|_| "图片已读取，但压缩失败，请检查本机可用空间后重试。")
}

// A producer may advertise PNG and then supply an empty buffer. Continue to
// TIFF or DIB without mixing data from a later copy operation.
fn try_formats<T>(
    formats: impl IntoIterator<Item = T>,
    mut read: impl FnMut(T) -> Result<Option<DynamicImage>>,
) -> Result<Paste> {
    let mut reason = UNREADABLE;
    for format in formats {
        match read(format) {
            Ok(Some(image)) => return prepare(image),
            Ok(None) => (),
            Err(CHANGED) => return Err(CHANGED),
            Err(e) if e != UNREADABLE => reason = e,
            Err(_) => (),
        }
    }
    Err(reason)
}

pub fn paste_image() -> bool {
    static READING: AtomicBool = AtomicBool::new(false);
    let Some(version) = platform::version() else {
        return false;
    };
    if READING.swap(true, Ordering::AcqRel) {
        return true;
    }
    let mut stamp = None;
    with_app(|app| stamp = app.begin_paste());
    let Some(stamp) = stamp else {
        READING.store(false, Ordering::Release);
        return false;
    };
    if std::thread::Builder::new()
        .name("rble-paste".into())
        .spawn(move || {
            let result = platform::read(version);
            READING.store(false, Ordering::Release);
            let _ =
                slint::invoke_from_event_loop(move || with_app(|app| app.pasted(stamp, result)));
        })
        .is_err()
    {
        READING.store(false, Ordering::Release);
        with_app(|app| app.pasted(stamp, Err(BUSY)));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_dib_padded_rows_and_v5_alpha() {
        let mut dib = vec![0; 40];
        dib[..4].copy_from_slice(&40u32.to_le_bytes());
        dib[4..8].copy_from_slice(&1u32.to_le_bytes());
        dib[8..12].copy_from_slice(&2u32.to_le_bytes());
        dib[12] = 1;
        dib[14] = 24;
        dib.extend_from_slice(&[0, 0, 255, 0, 255, 0, 0, 0]);
        assert_eq!(
            decode_dib(&mut dib).unwrap().to_rgb8().as_raw(),
            &[0, 0, 255, 255, 0, 0]
        );
        dib.truncate(40);
        dib.resize(124, 0);
        dib[0] = 124;
        dib[8..12].copy_from_slice(&(-1i32).to_le_bytes());
        dib[14] = 32;
        dib[16] = 3;
        dib[42] = 255;
        dib[45] = 255;
        dib[48] = 255;
        dib[55] = 255;
        dib.extend_from_slice(&[40, 30, 20, 170]);
        assert_eq!(
            decode_dib(&mut dib).unwrap().to_rgba8().as_raw(),
            &[20, 30, 40, 170]
        );
        let mut dib = dib.split_off(124 - 56);
        dib[4..8].copy_from_slice(&8000u32.to_le_bytes());
        dib[8..12].copy_from_slice(&4000u32.to_le_bytes());
        assert_eq!(decode_dib(&mut dib).unwrap_err(), LARGE);
    }

    #[test]
    fn bad_preferred_format_does_not_hide_a_valid_alternative() {
        assert!(matches!(
            try_formats([0, 1], |f| if f == 0 {
                Err(UNREADABLE)
            } else {
                Ok(Some(DynamicImage::new_rgb8(1, 1)))
            }),
            Ok(Paste::Photo(_))
        ));
        assert!(matches!(
            try_formats([0, 1], |f| if f == 0 { Err(CHANGED) } else { panic!() }),
            Err(CHANGED)
        ));
    }

    #[test]
    fn copied_files_obey_the_same_count_and_format_as_the_picker() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("照片 1.JpG");
        std::fs::write(&path, [0u8]).unwrap();
        assert!(
            matches!(from_files(vec![path.clone()]),Ok(Paste::Files(files)) if files==[path.clone()])
        );
        assert!(from_files(vec![path; 5]).is_err());
        assert!(from_files(vec!["relative.jpg".into()]).is_err());
        assert!(from_files(vec!["https://example.org/test.jpg".into()]).is_err());
    }
}
