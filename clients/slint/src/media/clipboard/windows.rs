use super::*;
use clipboard_win::{
    Clipboard,
    formats::{CF_DIB, CF_DIBV5, CF_HDROP, CF_TIFF},
    is_format_avail, raw, register_format, seq_num, size,
};
use std::num::NonZeroU32;

fn formats() -> impl Iterator<Item = u32> {
    [
        "PNG",
        "image/png",
        "JFIF",
        "image/jpeg",
        "image/webp",
        "WebP",
    ]
    .into_iter()
    .filter_map(register_format)
    .map(NonZeroU32::get)
    .chain([CF_DIBV5, CF_DIB, CF_TIFF])
}

pub(super) fn version() -> Option<NonZeroU32> {
    let version = seq_num()?;
    (is_format_avail(CF_HDROP) || formats().any(is_format_avail)).then_some(version)
}

fn open(version: NonZeroU32) -> Result<Clipboard> {
    for _ in 0..10 {
        if let Ok(board) = Clipboard::new() {
            if seq_num() != Some(version) {
                return Err(CHANGED);
            }
            return Ok(board);
        }
        std::thread::sleep(std::time::Duration::from_millis(12));
    }
    Err(BUSY)
}

pub(super) fn read(version: NonZeroU32) -> Result<Paste> {
    if is_format_avail(CF_HDROP) {
        let mut files = Vec::new();
        {
            let _board = open(version)?;
            if size(CF_HDROP).is_some_and(|n| n.get() <= 512 * 1024) {
                let _ = raw::get_file_list_path(&mut files);
            }
        }
        let count = files.len();
        let paths = from_files(files);
        if paths.is_ok() || count > 1 || !formats().any(is_format_avail) {
            return paths;
        }
    }
    try_formats(formats().filter(|&f| is_format_avail(f)), |format| {
        let mut bytes = {
            let _board = open(version)?;
            let len = size(format).ok_or(UNREADABLE)?.get();
            if len > MAX_BYTES {
                return Err(LARGE);
            }
            let mut data = vec![0; len];
            if raw::get(format, &mut data).map_err(|_| UNREADABLE)? != len {
                return Err(UNREADABLE);
            }
            data
        };
        // Release the OS clipboard before decoding or compressing a screenshot.
        if matches!(format, CF_DIBV5 | CF_DIB) {
            decode_dib(&mut bytes)
        } else {
            decode(&bytes)
        }
        .map(Some)
    })
}
