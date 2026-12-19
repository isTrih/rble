//! Only invoked for an explicit Paste action in the message editor. Keep
//! ordinary text paste in Slint and leave the OS clipboard untouched.
use crate::controller::with_app;
use std::sync::atomic::{AtomicBool, Ordering};
use tempfile::NamedTempFile;

static BUSY: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
fn has_image() -> bool {
    use windows_sys::Win32::System::DataExchange::{
        IsClipboardFormatAvailable, RegisterClipboardFormatW,
    };
    // SAFETY: numeric format queries only. The PNG format name is static.
    unsafe {
        let png = RegisterClipboardFormatW(windows_sys::w!("PNG"));
        [8, 17, png]
            .into_iter()
            .any(|format| format != 0 && IsClipboardFormatAvailable(format) != 0)
    }
}
#[cfg(target_os = "macos")]
fn has_image() -> bool {
    unsafe extern "C" {
        fn rble_has_image() -> bool;
    }
    // SAFETY: a synchronous pasteboard type query on the main thread.
    unsafe { rble_has_image() }
}
fn encode(picture: arboard::ImageData<'_>) -> Option<NamedTempFile> {
    let pixels = picture.width.checked_mul(picture.height)?;
    if pixels == 0
        || pixels > 16_777_216
        || picture.width > 8192
        || picture.height > 8192
        || picture.bytes.len() != pixels * 4
    {
        return None;
    }
    let mut output = tempfile::Builder::new().suffix(".png").tempfile().ok()?;
    let mut encoder = png::Encoder::new(
        output.as_file_mut(),
        picture.width as u32,
        picture.height as u32,
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&picture.bytes).ok()?;
    writer.finish().ok()?;
    Some(output)
}
pub fn paste_image() -> bool {
    let mut context = None;
    with_app(|app| context = app.selection("image"));
    let Some(context) = context else { return false };
    if !has_image() {
        return false;
    }
    if BUSY.swap(true, Ordering::AcqRel) {
        return true;
    }
    if std::thread::Builder::new()
        .name("rble-paste".into())
        .spawn(move || {
            let file = arboard::Clipboard::new()
                .and_then(|mut c| c.get_image())
                .ok()
                .and_then(encode);
            let _ = slint::invoke_from_event_loop(move || {
                BUSY.store(false, Ordering::Release);
                with_app(|app| app.pasted(context, file));
            });
        })
        .is_err()
    {
        BUSY.store(false, Ordering::Release);
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn temporary_image_never_replaces_a_user_file() {
        let file = encode(arboard::ImageData {
            width: 1,
            height: 1,
            bytes: (&[20, 30, 40, 255][..]).into(),
        })
        .unwrap();
        let path = file.path().to_owned();
        assert!(std::fs::read(&path).unwrap().starts_with(b"\x89PNG"));
        drop(file);
        assert!(!path.exists());
        assert!(
            encode(arboard::ImageData {
                width: usize::MAX,
                height: 2,
                bytes: Default::default()
            })
            .is_none()
        );
    }
}
