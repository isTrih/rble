//! Only visible rows ask for decoration pixels. Decoding happens on a single
//! worker, and all Slint images stay in a bounded, account-local UI pool.
use crate::{
    ArtworkLayer, CutLines, Patch, Skin, State,
    controller::{artwork::decode, with_app},
};
use rble_desktop::{
    Artwork, Decoration, DecorationKey, FixedRegions, SliceGrid, render::TexturePool,
};
use slint::{Color, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};
use std::{
    cell::RefCell,
    collections::HashSet,
    sync::{
        OnceLock,
        mpsc::{SyncSender, sync_channel},
    },
};

pub(super) type Pixels = SharedPixelBuffer<Rgba8Pixel>;
const MIB: usize = 1024 * 1024;

struct Cache {
    epoch: u64,
    pending: HashSet<DecorationKey>,
    skins: TexturePool<DecorationKey, Skin>,
    portraits: TexturePool<DecorationKey, Skin>,
}
thread_local! {
    static CACHE:RefCell<Cache>=RefCell::new(Cache{epoch:0,pending:HashSet::new(),skins:TexturePool::new(18*MIB),portraits:TexturePool::new(6*MIB)});
}
impl Cache {
    fn get(&mut self, k: &DecorationKey) -> Option<&Skin> {
        self.skins.get(k).or_else(|| self.portraits.get(k))
    }
}
fn key(value: &str) -> Option<DecorationKey> {
    let (a, r) = value.split_once('/')?;
    let (asset_id, revision) = if matches!(a, "avatar" | "cover") {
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
    super::thumbnail::clear();
    CACHE.with_borrow_mut(|c| {
        c.pending.clear();
        c.skins.clear();
        c.portraits.clear();
        c.epoch = c.epoch.wrapping_add(1);
    });
    ui.set_skin_revision(ui.get_skin_revision().wrapping_add(1));
}
pub fn get(value: SharedString, _revision: i32) -> Skin {
    key(&value)
        .and_then(|k| CACHE.with_borrow_mut(|c| c.get(&k).cloned()))
        .unwrap_or_default()
}
pub fn request(value: SharedString, motion: bool) {
    let Some(mut k) = key(&value) else { return };
    let _ = slint::invoke_from_event_loop(move || {
        CACHE.with_borrow_mut(|c| {
            if let Some(s) = c.get(&k) {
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
    hollow: bool,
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
        // A star, ribbon or translucent tint in the middle must not sink the
        // entire frame behind the card. Only protect solid legacy backgrounds.
        let hollow = (2..=6).any(|y| {
            (2..=6).any(|x| image.get_pixel(x * image.width() / 8, y * image.height() / 8)[3] < 250)
        });
        Some(Self {
            still,
            frames,
            hollow,
        })
    }
    fn layer(self, item: &Artwork, cuts: CutLines) -> ArtworkLayer {
        let delays = item
            .motion
            .as_ref()
            .map(|m| m.delays.iter().map(|v| *v as i32).collect::<Vec<_>>())
            .unwrap_or_default();
        ArtworkLayer {
            cuts,
            hollow: self.hollow,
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

pub(crate) fn region_values(fixed: FixedRegions) -> ModelRc<i32> {
    let mut values = Vec::with_capacity(12);
    values.extend(fixed.corners.map(i32::from));
    for interval in fixed.edges {
        values.extend(interval.unwrap_or_default().map(i32::from));
    }
    model(values)
}
#[cfg(test)]
fn cuts(edges: [u16; 4], size: [u32; 2], scale: f32) -> CutLines {
    grid_cuts(edges, size, Some(scale), FixedRegions::default())
}

pub(crate) fn grid_cuts(
    edges: [u16; 4],
    [w, h]: [u32; 2],
    unit: Option<f32>,
    fixed: FixedRegions,
) -> CutLines {
    let Some(grid) = SliceGrid::new([w, h], edges, fixed, unit) else {
        return CutLines::default();
    };
    let [top, right, bottom, left] = edges.map(i32::from);
    CutLines {
        scale: grid.unit,
        min_w: grid.minimum[0] as i32,
        min_h: grid.minimum[1] as i32,
        width: w as i32,
        height: h as i32,
        top,
        right,
        bottom,
        left,
        fixed: region_values(fixed),
        frame: unit.is_none(),
    }
}

pub(crate) fn patches(c: CutLines, w: i32, h: i32, width: f32, height: f32) -> ModelRc<Patch> {
    use slint::Model;
    if w <= 0 || h <= 0 || width <= 0. || height <= 0. {
        return ModelRc::default();
    }
    let at = |i| c.fixed.row_data(i).unwrap_or_default() as u16;
    let fixed = FixedRegions {
        corners: std::array::from_fn(|i| at(i) != 0),
        edges: std::array::from_fn(|i| {
            let a = at(4 + i * 2);
            (a != 0).then(|| [a, at(5 + i * 2)])
        }),
    };
    let Some(grid) = SliceGrid::new(
        [c.width as u32, c.height as u32],
        [c.top, c.right, c.bottom, c.left].map(|n| n as u16),
        fixed,
        (!c.frame).then_some(c.scale),
    ) else {
        return ModelRc::default();
    };
    let mut out = Vec::with_capacity(if fixed.edges.iter().any(Option::is_some) {
        17
    } else {
        9
    });
    // Thumbnails can be smaller than the grid's minimum. Fit the entire
    // layout and keep the exact shared endpoints, even at half-pixel ties.
    let fit = |size: f32, min: u32| {
        let span = min as f32;
        // Divide first so the outer edge is exactly 1 * size, including
        // when an inexact ratio such as 44/162 lands on a half pixel.
        move |pos: f32| if size < span { pos / span * size } else { pos }
    };
    let fit_x = fit(width, grid.minimum[0]);
    let fit_y = fit(height, grid.minimum[1]);
    grid.draw([width, height], |x, y| {
        let [sx, ex] = grid.pixels(x, 0, w as u32).map(|n| n as i32);
        let [sy, ey] = grid.pixels(y, 1, h as u32).map(|n| n as i32);
        out.push(Patch {
            sx,
            sy,
            sw: ex - sx,
            sh: ey - sy,
            x: fit_x(x[2]),
            y: fit_y(y[2]),
            right: fit_x(x[3]),
            bottom: fit_y(y[3]),
        });
    });
    model(out)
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
                    .map(|insets| {
                        grid_cuts(
                            insets,
                            [d.base.width, d.base.height],
                            d.frame_outset.is_none().then_some(d.bubble_scale),
                            d.fixed_regions.unwrap_or_default(),
                        )
                    })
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
            frame_outset: i32::from(
                d.frame_outsets
                    .and_then(|edges| edges.into_iter().max())
                    .or(d.frame_outset)
                    .unwrap_or_default(),
            ),
            frame_outsets: model(d.frame_outsets.unwrap_or_default().map(i32::from).to_vec()),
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
    Resize(u64, Pixels, [u32; 2]),
    Cached(u64, DecorationKey, Box<Decoration>),
    Draft(String, Box<rble_desktop::ImportedCosmetic>),
}

pub(super) fn resize(id: u64, pixels: Pixels, size: [u32; 2]) -> bool {
    worker().is_some_and(|tx| tx.try_send(Job::Resize(id, pixels, size)).is_ok())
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
                        Job::Resize(id, pixels, size) => {
                            super::thumbnail::process(id, pixels, size);
                            continue;
                        }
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
                            // Large animated skins can evict one another. Keep the
                            // static portrait in its own bounded pool across channels.
                            let pool = if !key.motion && ready.data.kind == "avatar" {
                                &mut c.portraits
                            } else {
                                &mut c.skins
                            };
                            pool.put(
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
            (top_left.sw, top_left.sh, top_left.right, top_left.bottom),
            (8, 4, 16., 8.)
        );
        let center = large.row_data(4).unwrap();
        assert_eq!((center.sx, center.sy, center.sw, center.sh), (8, 4, 50, 37));
        assert_eq!(
            (center.x, center.y, center.right, center.bottom),
            (16., 8., 238., 46.)
        );
        let small = make(15., 30.);
        let cap = small.row_data(8).unwrap();
        assert_eq!((cap.right, cap.bottom, cap.sw, cap.sh), (15., 30., 6, 7));
        assert_eq!(small.row_data(4).unwrap().right, cap.x);
        assert_eq!(small.row_data(4).unwrap().bottom, cap.y);
        assert_eq!(
            small
                .iter()
                .map(|p| (p.right - p.x) * (p.bottom - p.y))
                .sum::<f32>(),
            450.
        );
    }

    #[test]
    fn thumbnail_keeps_the_outermost_pixel_at_a_fractional_origin() {
        use slint::Model;
        let fixed = FixedRegions {
            corners: [false, false, true, false],
            edges: [None, Some([111, 733]), None, None],
        };
        let grid = grid_cuts([9, 15, 14, 21], [160, 96], None, fixed);
        let tiles = patches(grid, 160, 96, 44., 44.);
        for dpi in [1., 1.25, 1.5, 1.75, 2., 3.] {
            let x = |v: f32| ((v + 17.375) / (1. / dpi)).round() as i32;
            let y = |v: f32| ((v + 6.5) / (1. / dpi)).round() as i32;
            let area = tiles
                .iter()
                .map(|p| (x(p.right) - x(p.x)) * (y(p.bottom) - y(p.y)))
                .sum::<i32>();
            assert_eq!(area, (x(44.) - x(0.)) * (y(44.) - y(0.)));
        }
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
                    assert_eq!(a.right - a.x, b.right - b.x);
                }
                if i / 3 != 1 {
                    assert_eq!(a.bottom - a.y, b.bottom - b.y);
                }
            }
            assert_eq!(
                many.iter()
                    .map(|p| (p.right - p.x) * (p.bottom - p.y))
                    .sum::<f32>(),
                w * h
            );
        }
    }
    #[test]
    fn slice_caps_preserve_a_center_even_in_small_animated_tiles() {
        use slint::Model;
        let grid = cuts([7, 5, 8, 4], [10, 16], 1.);
        assert!(
            patches(grid, 1, 1, 35., 28.)
                .iter()
                .all(|p| (p.sx, p.sy, p.sw, p.sh) == (0, 0, 1, 1))
        );
        assert_eq!(key("avatar/12").unwrap().revision, 0);
        assert_eq!(key("42/7").unwrap().revision, 7);
        assert!(key("no/such/key").is_none());
    }
}
