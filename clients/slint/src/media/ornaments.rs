//! Only visible rows ask for decoration pixels. Decoding happens on a single
//! worker, and all Slint images stay in a bounded, account-local UI pool.
use crate::{
    ArtworkLayer, CutLines, Patch, Skin, State,
    controller::{artwork::decode, with_app},
};
use rble_desktop::{Artwork, Decoration, DecorationKey, render::TexturePool};
use slint::{Color, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};
use std::{
    cell::RefCell,
    collections::HashSet,
    sync::{
        OnceLock,
        mpsc::{SyncSender, sync_channel},
    },
};

type Pixels = SharedPixelBuffer<Rgba8Pixel>;
const MIB: usize = 1024 * 1024;

struct Cache {
    epoch: u64,
    pending: HashSet<DecorationKey>,
    skins: TexturePool<DecorationKey, Skin>,
}
thread_local! {
    static CACHE:RefCell<Cache>=RefCell::new(Cache{epoch:0,pending:HashSet::new(),skins:TexturePool::new(24*MIB)});
}
fn key(value: &str) -> Option<DecorationKey> {
    let (a, r) = value.split_once('/')?;
    let (asset_id, revision) = if a == "avatar" {
        (r.parse().ok()?, 0)
    } else {
        (a.parse().ok()?, r.parse().ok()?)
    };
    (asset_id > 0 && revision >= 0).then_some(DecorationKey {
        asset_id,
        revision,
        motion: false,
    })
}
pub fn clear(ui: &State) {
    CACHE.with_borrow_mut(|c| {
        c.pending.clear();
        c.skins.clear();
        c.epoch = c.epoch.wrapping_add(1);
    });
    ui.set_skin_revision(ui.get_skin_revision().wrapping_add(1));
}
pub fn get(value: SharedString, _revision: i32) -> Skin {
    key(&value)
        .and_then(|k| CACHE.with_borrow_mut(|c| c.skins.get(&k).cloned()))
        .unwrap_or_default()
}
pub fn request(value: SharedString, motion: bool) {
    let Some(mut k) = key(&value) else { return };
    let _ = slint::invoke_from_event_loop(move || {
        CACHE.with_borrow_mut(|c| {
            if let Some(s) = c.skins.get(&k) {
                if !motion || !s.playable || s.loaded_motion {
                    return;
                }
                k.motion = true;
            }
            if c.pending.contains(&k) {
                return;
            }
            with_app(|app| {
                if app.decoration(k) {
                    c.pending.insert(k);
                }
            });
        })
    });
}

fn pixels(image: &image::RgbaImage) -> Pixels {
    Pixels::clone_from_slice(image.as_raw(), image.width(), image.height())
}
struct Surface {
    still: Pixels,
    frames: Vec<Pixels>,
}
impl Surface {
    fn read(item: &Artwork, used: &mut usize) -> Option<Self> {
        let image = decode(&item.path)?;
        *used += image.len();
        if *used > 16 * MIB {
            return None;
        }
        let still = pixels(&image);
        let mut frames = Vec::new();
        if let Some(m) = &item.motion {
            let size = m.width as usize * m.height as usize * 4 * m.delays.len();
            if *used + size <= 16 * MIB
                && let Some(sheet) = decode(&m.path)
                && sheet.width() == m.width * m.columns
                && sheet.height() == m.height * (m.delays.len() as u32).div_ceil(m.columns)
            {
                for i in 0..m.delays.len() as u32 {
                    let tile = image::imageops::crop_imm(
                        &sheet,
                        (i % m.columns) * m.width,
                        (i / m.columns) * m.height,
                        m.width,
                        m.height,
                    );
                    frames.push(pixels(&tile.to_image()));
                }
                *used += size;
            }
        }
        Some(Self { still, frames })
    }
    fn layer(self, item: &Artwork, cuts: CutLines) -> ArtworkLayer {
        let delays = item
            .motion
            .as_ref()
            .map(|m| m.delays.iter().map(|v| *v as i32).collect::<Vec<_>>())
            .unwrap_or_default();
        ArtworkLayer {
            cuts,
            still: Image::from_rgba8(self.still),
            frames: model(self.frames.into_iter().map(Image::from_rgba8).collect()),
            delays: model(delays),
            alpha: item.opacity,
            looping: item.looping,
            zoom: item.scale,
            dx: item.dx,
            dy: item.dy,
        }
    }
}

pub(crate) fn cuts([top, right, bottom, left]: [u16; 4], [w, h]: [u32; 2], scale: f32) -> CutLines {
    if u32::from(left) + u32::from(right) >= w || u32::from(top) + u32::from(bottom) >= h {
        return CutLines::default();
    }
    let minimum = |a: u16, b: u16| ((f32::from(a) + f32::from(b)) * scale).ceil() as i32 + 2;
    CutLines {
        scale,
        min_w: minimum(left, right),
        min_h: minimum(top, bottom),
        width: w as i32,
        height: h as i32,
        top: top.into(),
        right: right.into(),
        bottom: bottom.into(),
        left: left.into(),
    }
}

// Reserve the caps before measuring text. Even an undersized host temporarily
// clipping its children must not shrink caps and grow them back on the next frame.
pub(crate) fn patches(c: CutLines, w: i32, h: i32, width: f32, height: f32) -> ModelRc<Patch> {
    if w <= 0 || h <= 0 || width <= 0. || height <= 0. {
        return ModelRc::default();
    }
    let [t, r, b, l] = slices(
        [c.top, c.right, c.bottom, c.left].map(|n| n as u16),
        [c.width as u32, c.height as u32],
        [w as u32, h as u32],
    )
    .map(i32::from);
    let scale = c.scale;
    let width = width.max(c.min_w as f32);
    let height = height.max(c.min_h as f32);
    let edge = |size: i32, cap: i32| if size == 0 { 0. } else { cap as f32 * scale };
    let xs = [0, l, w - r, w];
    let ys = [0, t, h - b, h];
    let dx = [0., edge(l, c.left), width - edge(r, c.right), width];
    let dy = [0., edge(t, c.top), height - edge(b, c.bottom), height];
    let mut out = Vec::with_capacity(9);
    for row in 0..3 {
        for col in 0..3 {
            let patch = Patch {
                sx: xs[col],
                sy: ys[row],
                sw: xs[col + 1] - xs[col],
                sh: ys[row + 1] - ys[row],
                x: dx[col],
                y: dy[row],
                w: dx[col + 1] - dx[col],
                h: dy[row + 1] - dy[row],
            };
            if patch.sw > 0 && patch.sh > 0 && patch.w > 0. && patch.h > 0. {
                out.push(patch);
            }
        }
    }
    model(out)
}
fn slices(edges: [u16; 4], source: [u32; 2], target: [u32; 2]) -> [u16; 4] {
    let axis = |a: u16, b: u16, src: u32, dst: u32| {
        if src == 0 || dst == 0 {
            return [0, 0];
        }
        let scale =
            |v| ((u64::from(v) * u64::from(dst) + u64::from(src / 2)) / u64::from(src)) as u32;
        let left = scale(a).min(dst - 1);
        [left as u16, scale(b).min(dst - 1 - left) as u16]
    };
    let [top, bottom] = axis(edges[0], edges[2], source[1], target[1]);
    let [left, right] = axis(edges[3], edges[1], source[0], target[0]);
    [top, right, bottom, left]
}
fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}
struct Prepared {
    data: Box<Decoration>,
    base: Surface,
    layers: Vec<Option<Surface>>,
    corner: Option<Surface>,
    bytes: usize,
}
impl Prepared {
    fn read(data: Box<Decoration>) -> Option<Self> {
        let mut bytes = 0;
        let base = Surface::read(&data.base, &mut bytes)?;
        let layers = data
            .layers
            .iter()
            .map(|v| Surface::read(v, &mut bytes))
            .collect();
        let corner = data
            .corner
            .as_ref()
            .and_then(|v| Surface::read(v, &mut bytes));
        Some(Self {
            data,
            base,
            layers,
            corner,
            bytes,
        })
    }
    fn finish(self, motion: bool) -> Skin {
        let d = self.data;
        let [t, r, b, l] = d.padding.unwrap_or_default().map(i32::from);
        let color = |n| Color::from_argb_encoded(0xff000000 | n);
        let ink = d.text_color.unwrap_or(if d.kind == "title" {
            0x383b8c
        } else {
            0x2a324a
        });
        let shade = |v: Option<&u32>| v.copied().map(color).unwrap_or_default();
        Skin {
            base: self.base.layer(
                &d.base,
                d.insets
                    .map(|insets| cuts(insets, [d.base.width, d.base.height], d.bubble_scale))
                    .unwrap_or_default(),
            ),
            layers: model(
                self.layers
                    .into_iter()
                    .zip(&d.layers)
                    // Preserve source indexes for reordering partially cached frame layers.
                    .map(|(p, i)| {
                        p.map(|part| part.layer(i, Default::default()))
                            .unwrap_or_default()
                    })
                    .collect(),
            ),
            corner: self
                .corner
                .zip(d.corner.as_ref())
                .map(|(p, i)| p.layer(i, Default::default()))
                .unwrap_or_default(),
            playable: d.can_animate,
            loaded_motion: motion,
            ink: color(ink),
            link: color(d.link_color.unwrap_or(0x424cb9)),
            fade_from: shade(d.gradient.first()),
            fade_to: shade(d.gradient.last()),
            top: t,
            right: r,
            bottom: b,
            left: l,
        }
    }
}
enum Job {
    Cached(u64, DecorationKey, Box<Decoration>),
    Draft(String, Box<rble_desktop::ImportedCosmetic>),
}

pub(crate) fn preview(request: String, draft: Box<rble_desktop::ImportedCosmetic>) -> bool {
    worker().is_some_and(|tx| tx.try_send(Job::Draft(request, draft)).is_ok())
}

fn read_preview(request: String, draft: rble_desktop::ImportedCosmetic) {
    let layer = draft
        .artwork()
        .and_then(|art| Surface::read(&art, &mut 0).map(|surface| (surface, art)));
    let _ = slint::invoke_from_event_loop(move || {
        let layer = layer.map(|(surface, art)| surface.layer(&art, Default::default()));
        with_app(|app| app.catalog_preview(&request, draft.asset, layer));
    });
}

fn worker() -> Option<&'static SyncSender<Job>> {
    static TX: OnceLock<Option<SyncSender<Job>>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = sync_channel::<Job>(32);
        std::thread::Builder::new()
            .name("rble-artwork".into())
            .spawn(move || {
                for job in rx {
                    let (epoch, key, data) = match job {
                        Job::Draft(request, draft) => {
                            read_preview(request, *draft);
                            continue;
                        }
                        Job::Cached(epoch, key, data) => (epoch, key, data),
                    };
                    let ready = Prepared::read(data);
                    let _ = slint::invoke_from_event_loop(move || {
                        let changed = CACHE.with_borrow_mut(|c| {
                            if epoch != c.epoch || !c.pending.remove(&key) {
                                return false;
                            }
                            let Some(ready) = ready else { return false };
                            c.skins.put(
                                DecorationKey {
                                    motion: false,
                                    ..key
                                },
                                ready.bytes,
                                ready.finish(key.motion),
                            )
                        });
                        if changed {
                            with_app(|app| app.skin_ready());
                        }
                    });
                }
            })
            .ok()?;
        Some(tx)
    })
    .as_ref()
}
pub fn accept(key: DecorationKey, data: Option<Box<Decoration>>) {
    CACHE.with_borrow_mut(|c| {
        if !c.pending.contains(&key) {
            return;
        }
        if let Some(data) = data
            && let Some(tx) = worker()
            && tx.try_send(Job::Cached(c.epoch, key, data)).is_ok()
        {
            return;
        }
        c.pending.remove(&key);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nine_slice_preserves_marker_positions_and_covers_the_target() {
        use slint::Model;
        let make =
            |width, height| patches(cuts([8, 12, 14, 16], [128, 96], 1.), 64, 48, width, height);
        let large = make(250., 60.);
        assert_eq!(large.row_count(), 9);
        let top_left = large.row_data(0).unwrap();
        assert_eq!(
            (top_left.sw, top_left.sh, top_left.w, top_left.h),
            (8, 4, 16., 8.)
        );
        let center = large.row_data(4).unwrap();
        assert_eq!((center.sx, center.sy, center.sw, center.sh), (8, 4, 50, 37));
        assert_eq!(
            (center.x, center.y, center.w, center.h),
            (16., 8., 222., 38.)
        );
        let small = make(15., 30.);
        let cap = small.row_data(8).unwrap();
        assert_eq!((cap.w, cap.h, cap.sw, cap.sh), (12., 14., 6, 7));
        assert_eq!(small.row_data(4).unwrap().w, 2.);
        assert_eq!(small.iter().map(|p| p.w * p.h).sum::<f32>(), 900.);
    }

    #[test]
    fn glyph_scale_locks_all_corners_and_both_edge_axes() {
        use slint::Model;
        let grid = cuts([28, 52, 24, 40], [160, 96], 0.5);
        let make = |w, h| patches(grid.clone(), 80, 48, w, h);
        let one = make(48., 28.);
        for (w, h) in [(48., 92.), (355., 28.), (355., 192.)] {
            let many = make(w, h);
            assert_eq!(many.row_count(), 9);
            for (i, (a, b)) in one.iter().zip(many.iter()).enumerate() {
                assert_eq!((a.sx, a.sy, a.sw, a.sh), (b.sx, b.sy, b.sw, b.sh));
                if i % 3 != 1 {
                    assert_eq!(a.w, b.w);
                }
                if i / 3 != 1 {
                    assert_eq!(a.h, b.h);
                }
            }
            assert_eq!(many.iter().map(|p| p.w * p.h).sum::<f32>(), w * h);
        }
    }
    #[test]
    fn slice_caps_preserve_a_center_even_in_small_animated_tiles() {
        assert_eq!(slices([8, 12, 8, 6], [160, 80], [80, 40]), [4, 6, 4, 3]);
        assert_eq!(slices([7, 5, 8, 4], [10, 16], [1, 1]), [0; 4]);
        assert_eq!(key("avatar/12").unwrap().revision, 0);
        assert_eq!(key("42/7").unwrap().revision, 7);
        assert!(key("no/such/key").is_none());
    }
}
