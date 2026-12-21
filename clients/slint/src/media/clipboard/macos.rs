use super::*;
use objc2::rc::autoreleasepool;
use objc2_app_kit::NSPasteboard;
use objc2_foundation::{NSArray, NSString, ns_string};

fn images() -> [&'static NSString; 5] {
    [
        ns_string!("public.png"),
        ns_string!("public.jpeg"),
        ns_string!("org.webmproject.webp"),
        ns_string!("public.webp"),
        ns_string!("public.tiff"),
    ]
}

fn available(board: &NSPasteboard) -> Option<isize> {
    let version = board.changeCount();
    let mut formats = images().to_vec();
    formats.push(ns_string!("public.file-url"));
    board
        .availableTypeFromArray(&NSArray::from_slice(&formats))
        .map(|_| version)
}

pub(super) fn version() -> Option<isize> {
    available(&NSPasteboard::generalPasteboard())
}

fn fetch(board: &NSPasteboard, version: isize) -> Result<Paste> {
    let unchanged = || {
        if board.changeCount() == version {
            Ok(())
        } else {
            Err(CHANGED)
        }
    };
    unchanged()?;
    let file_type = ns_string!("public.file-url");
    if board
        .availableTypeFromArray(&NSArray::from_slice(&[file_type]))
        .is_some()
        && let Some(items) = board.pasteboardItems()
    {
        if items.len() > 4 {
            return Err("每条消息最多可以粘贴 4 张图片。");
        }
        let paths = items
            .iter()
            .map(|item| {
                let value = item.stringForType(file_type).ok_or(UNREADABLE)?;
                let url = url::Url::parse(&value.to_string()).map_err(|_| UNREADABLE)?;
                if url.scheme() != "file" || url.host_str().is_some() {
                    return Err(UNREADABLE);
                }
                url.to_file_path().map_err(|_| UNREADABLE)
            })
            .collect::<Result<Vec<_>>>()
            .and_then(from_files);
        unchanged()?;
        if paths.is_ok()
            || items.len() > 1
            || board
                .availableTypeFromArray(&NSArray::from_slice(&images()))
                .is_none()
        {
            return paths;
        }
    }
    try_formats(images(), |format| {
        unchanged()?;
        let Some(bytes) = board.dataForType(format) else {
            return Ok(None);
        };
        unchanged()?;
        if bytes.len() > MAX_BYTES {
            return Err(LARGE);
        }
        decode(&bytes.to_vec()).map(Some)
    })
}

pub(super) fn read(version: isize) -> Result<Paste> {
    autoreleasepool(|_| fetch(&NSPasteboard::generalPasteboard(), version))
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::NSData;

    #[test]
    fn private_pasteboard_png_only_tiff_fallback_files_and_text() {
        let board = NSPasteboard::pasteboardWithUniqueName();
        let put = |format: &NSString, data: &[u8]| {
            assert!(board.setData_forType(Some(&NSData::with_bytes(data)), format))
        };
        let data = |kind| {
            let mut bytes = Cursor::new(Vec::new());
            DynamicImage::new_rgba8(2, 1)
                .write_to(&mut bytes, kind)
                .unwrap();
            bytes.into_inner()
        };
        let image = || fetch(&board, available(&board).unwrap());
        put(ns_string!("public.utf8-plain-text"), b"/tmp/photo.png");
        assert!(available(&board).is_none());
        board.clearContents();
        put(ns_string!("public.png"), &data(image::ImageFormat::Png));
        assert!(matches!(image(), Ok(Paste::Photo(_))));
        let stamp = available(&board).unwrap();
        board.clearContents();
        put(ns_string!("public.png"), b"broken");
        put(ns_string!("public.tiff"), &data(image::ImageFormat::Tiff));
        assert!(matches!(fetch(&board, stamp), Err(CHANGED)));
        assert!(matches!(image(), Ok(Paste::Photo(_))));
        board.clearContents();
        let file = tempfile::Builder::new().suffix(".png").tempfile().unwrap();
        let url = url::Url::from_file_path(file.path()).unwrap();
        put(ns_string!("public.file-url"), url.as_str().as_bytes());
        assert!(matches!(image(),Ok(Paste::Files(files)) if files==[file.path()]));
        board.clearContents();
    }
}
