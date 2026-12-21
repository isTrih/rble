//! Only visible rows ask for decoration pixels. Decoding happens on a single
//! worker, and all Slint images stay in a bounded, account-local UI pool.
use crate::{
    ArtworkLayer, Skin, State,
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
    fn layer(self, item: &Artwork, insets: Option<[u16; 4]>) -> ArtworkLayer {
        let image = |pixels: Pixels| {
            let mut img = Image::from_rgba8(pixels);
            if let Some(edges) = insets {
                let size = img.size();
                let [t, r, b, l] =
                    slices(edges, [item.width, item.height], [size.width, size.height]);
                img.set_nine_slice_edges(t, r, b, l);
            }
            img
        };
        let delays = item
            .motion
            .as_ref()
            .map(|m| m.delays.iter().map(|v| *v as i32).collect::<Vec<_>>())
            .unwrap_or_default();
        ArtworkLayer {
            still: image(self.still),
            frames: model(self.frames.into_iter().map(image).collect()),
            delays: model(delays),
            alpha: item.opacity,
            looping: item.looping,
            zoom: item.scale,
            dx: item.dx,
            dy: item.dy,
        }
    }
}

pub(crate) fn slices(edges: [u16; 4], source: [u32; 2], target: [u32; 2]) -> [u16; 4] {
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
        let [t, r, b, l] = d.padding.unwrap_or_default().map(|v| i32::from(v.min(32)));
        let color = |n| Color::from_argb_encoded(0xff000000 | n);
        let ink = d.text_color.unwrap_or(if d.kind == "title" {
            0x383b8c
        } else {
            0x2a324a
        });
        let shade = |v: Option<&u32>| v.copied().map(color).unwrap_or_default();
        Skin {
            base: self.base.layer(&d.base, d.insets),
            layers: model(
                self.layers
                    .into_iter()
                    .zip(&d.layers)
                    // Preserve source indexes for reordering partially cached frame layers.
                    .map(|(p, i)| p.map(|part| part.layer(i, None)).unwrap_or_default())
                    .collect(),
            ),
            corner: self
                .corner
                .zip(d.corner.as_ref())
                .map(|(p, i)| p.layer(i, None))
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
        let layer = layer.map(|(surface, art)| surface.layer(&art, None));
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
    fn slice_caps_preserve_a_center_even_in_small_animated_tiles() {
        assert_eq!(slices([8, 12, 8, 6], [160, 80], [80, 40]), [4, 6, 4, 3]);
        assert_eq!(slices([7, 5, 8, 4], [10, 16], [1, 1]), [0; 4]);
        assert_eq!(key("avatar/12").unwrap().revision, 0);
        assert_eq!(key("42/7").unwrap().revision, 7);
        assert!(key("no/such/key").is_none());
    }
}
