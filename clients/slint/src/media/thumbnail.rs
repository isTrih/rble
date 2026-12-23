//! FemtoVG's WGPU sampler is bilinear with one mip level. A 640px nameplate
//! on a 1x screen can otherwise lose entire strokes between texture samples.
use super::ornaments::{self, Pixels};
use slint::{Image, ModelNotify, ModelTracker};
use std::{cell::RefCell, collections::VecDeque};

// The Windows downsampling cache holds CPU pixel buffers. Grow on demand
// and keep a separate entry guard for tiny glyphs. GPU pools are unchanged.
#[cfg(windows)]
const LIMIT: usize = 100 * 1024 * 1024;
#[cfg(windows)]
const MAX_ENTRIES: usize = 2048;
#[cfg(not(windows))]
const LIMIT: usize = 8 * 1024 * 1024;
#[cfg(not(windows))]
const MAX_ENTRIES: usize = 128;

#[derive(Default)]
struct Cache {
    serial: u64,
    bytes: usize,
    items: VecDeque<Sample>,
}

struct Sample {
    id: u64,
    original: Image,
    size: [u32; 2],
    bytes: usize,
    result: Option<Image>,
    changed: ModelNotify,
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::default();
}

pub(super) fn clear() {
    CACHE.with_borrow_mut(|cache| {
        cache.items.clear();
        cache.bytes = 0;
    });
}

// Compute the displayed image, not the surrounding box. Do not touch large
// backgrounds, full-size photos or upscales. Nine-slice layers bypass this.
fn target([w, h]: [u32; 2], [x, y]: [i32; 2], cover: bool) -> Option<[u32; 2]> {
    if w == 0 || h == 0 || w.max(h) > 640 || x <= 0 || y <= 0 {
        return None;
    }
    let (sx, sy) = (x as f32 / w as f32, y as f32 / h as f32);
    let scale = sx.max(sy);
    if scale >= 0.9 {
        return None;
    }
    let size = if cover {
        [
            (w as f32 * scale).round().max(1.) as u32,
            (h as f32 * scale).round().max(1.) as u32,
        ]
    } else {
        [x as u32, y as u32]
    };
    (size[0].max(size[1]) <= 256).then_some(size)
}

pub(crate) fn sample(original: Image, x: i32, y: i32, cover: bool) -> Image {
    let src = original.size();
    let Some(size) = target([src.width, src.height], [x, y], cover) else {
        return original;
    };
    CACHE.with_borrow_mut(|cache| {
        // Slint images compare their shared backing buffers by identity. Keep
        // the source alive and charge both surfaces to the same small LRU.
        if let Some(i) = cache
            .items
            .iter()
            .position(|item| item.size == size && item.original == original)
        {
            let item = cache.items.remove(i).unwrap();
            let image = item.result.clone().unwrap_or_else(|| {
                item.changed.track_row_count_changes();
                original
            });
            cache.items.push_front(item);
            return image;
        }
        let id = cache.serial;
        cache.serial = id.wrapping_add(1);
        let Some(pixels) = original.to_rgba8() else {
            return original;
        };
        if !ornaments::resize(id, pixels, size) {
            return original;
        }
        let bytes = ((src.width * src.height + size[0] * size[1]) * 4) as usize;
        while cache.bytes + bytes > LIMIT || cache.items.len() >= MAX_ENTRIES {
            cache.bytes -= cache.items.pop_back().unwrap().bytes;
        }
        let changed = ModelNotify::default();
        changed.track_row_count_changes();
        cache.items.push_front(Sample {
            id,
            original: original.clone(),
            size,
            bytes,
            result: None,
            changed,
        });
        cache.bytes += bytes;
        original
    })
}

fn filtered(mut input: Pixels, [w, h]: [u32; 2]) -> Pixels {
    // Interpolate associated alpha so invisible RGB cannot bleed into text
    // and translucent edges. Clamp Lanczos overshoot to valid premultiplied RGBA.
    for p in input.make_mut_bytes().chunks_exact_mut(4) {
        let a = p[3] as u16;
        if a < 255 {
            for c in &mut p[..3] {
                *c = ((*c as u16 * a + 127) / 255) as u8;
            }
        }
    }
    let src = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(
        input.width(),
        input.height(),
        input.as_bytes(),
    )
    .unwrap();
    let mut out = image::imageops::resize(&src, w, h, image::imageops::FilterType::Lanczos3);
    for p in out.pixels_mut() {
        let a = p[3];
        for c in &mut p.0[..3] {
            *c = (*c).min(a);
        }
    }
    Pixels::clone_from_slice(out.as_raw(), w, h)
}

pub(super) fn process(id: u64, input: Pixels, size: [u32; 2]) {
    let image = filtered(input, size);
    let _ = slint::invoke_from_event_loop(move || {
        CACHE.with_borrow_mut(|cache| {
            // An evicted entry or a previous login must never be repopulated.
            if let Some(item) = cache.items.iter_mut().find(|item| item.id == id) {
                item.result = Some(Image::from_rgba8_premultiplied(image));
                item.changed.reset();
            }
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scale_icons_in_physical_pixels_and_preserve_alpha() {
        assert_eq!(target([640, 160], [76, 19], false), Some([76, 19]));
        assert_eq!(target([640, 160], [96, 24], false), Some([96, 24]));
        assert_eq!(target([160, 160], [51, 51], true), Some([51, 51]));
        assert_eq!(target([32, 32], [44, 44], true), None);
        let stripes: Vec<u8> = (0..160 * 160)
            .flat_map(|i| {
                if i % 2 == 0 {
                    [255, 0, 0, 255]
                } else {
                    [0, 255, 0, 0]
                }
            })
            .collect();
        let small = filtered(Pixels::clone_from_slice(&stripes, 160, 160), [17, 17]);
        for pixel in small.as_bytes().chunks_exact(4) {
            assert_eq!(&pixel[..3], &[pixel[3], 0, 0]);
            assert!((118..=138).contains(&pixel[3]));
        }
    }
}
