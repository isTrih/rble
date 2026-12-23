//! Cosmetic artwork follows the same trusted download path as community themes.
//! The first request is static. A visible renderer can ask for animation after
//! displaying the still. Unsupported formats never replace a working still.
use super::*;
use crate::pictures::{FixedRegions, SliceGrid, frame_insets};
use crate::{config::Resources, upload::Asset};
use rble_protocol::bubble::{BubbleTextBox, bubble_layout};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DecorationKey {
    pub asset_id: i64,
    /// Zero only for a personal avatar or profile cover.
    pub revision: i64,
    #[serde(default)]
    pub motion: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Artwork {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    /// Center offsets expressed as fractions of the original layer.
    pub dx: f32,
    pub dy: f32,
    pub opacity: f32,
    pub looping: bool,
    pub can_animate: bool,
    pub motion: Option<Motion>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Decoration {
    pub kind: String,
    pub base: Artwork,
    pub layers: Vec<Artwork>,
    pub corner: Option<Artwork>,
    /// Top, right, bottom, left in original pixels. Never platform font units.
    pub insets: Option<[u16; 4]>,
    pub fixed_regions: Option<FixedRegions>,
    pub frame_outset: Option<u16>,
    /// Top, right, bottom, left in logical points, independent of slice insets.
    pub frame_outsets: Option<[u16; 4]>,
    pub padding: Option<[u16; 4]>,
    /// Logical units per original pixel for the fixed nine-slice edges.
    pub bubble_scale: f32,
    pub text_color: Option<u32>,
    pub link_color: Option<u32>,
    pub gradient: Vec<u32>,
    pub can_animate: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Render {
    scale: Option<f32>,
    offset_x: Option<f32>,
    offset_y: Option<f32>,
    anchor: Option<[f32; 2]>,
    opacity: Option<f32>,
    looping: bool,
}
#[derive(Deserialize)]
struct Layer {
    static_key: String,
    width: u32,
    height: u32,
    animated_key: Option<String>,
    animated_format: Option<String>,
    #[serde(default)]
    render: Render,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Style {
    scale: Option<f32>,
    offset: Option<[f32; 2]>,
    layers: Vec<Layer>,
    corner: Option<Layer>,
    insets: Option<[u16; 4]>,
    fixed_regions: Option<FixedRegions>,
    frame_outset: Option<u16>,
    frame_outsets: Option<[u16; 4]>,
    padding: Option<[u16; 4]>,
    text_box: Option<BubbleTextBox>,
    color: Option<String>,
    text_color: Option<String>,
    link_color: Option<String>,
    gradient: Vec<String>,
}
#[derive(Deserialize)]
struct Catalog {
    kind: String,
    revision: i64,
    style: Style,
}

fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value).map_err(|_| invalid())
}

impl Style {
    fn validate(&self, kind: &str, base: &Layer) -> Result<()> {
        if !matches!(
            kind,
            "avatar"
                | "profile_cover"
                | "avatar_frame"
                | "badge"
                | "title"
                | "chat_bubble"
                | "profile_background"
                | "ui_background"
        ) || self.layers.len() > 4
            || self.gradient.len() > 8
            || (kind != "avatar_frame" && !self.layers.is_empty())
            || self.scale.is_some_and(|v| !(0.05..=8.).contains(&v))
            || self
                .offset
                .is_some_and(|v| v.iter().any(|n| n.abs() > 4096.))
        {
            return Err(invalid());
        }
        if self
            .frame_outset
            .is_some_and(|v| kind != "profile_background" || v > 48)
            || self
                .frame_outsets
                .is_some_and(|edges| kind != "profile_background" || edges.iter().any(|&v| v > 48))
            || (!matches!(kind, "chat_bubble" | "profile_background")
                && (self.insets.is_some() || self.fixed_regions.is_some()))
        {
            return Err(invalid());
        }
        if kind == "chat_bubble" {
            if self.insets.is_none()
                || self
                    .text_box
                    .is_some_and(|cell| !cell.fits(base.width, base.height))
                || !self.padding.is_some_and(|p| p.iter().all(|v| *v <= 1024))
            {
                return Err(invalid());
            }
        } else if self.text_box.is_some() || self.corner.is_some() || self.padding.is_some() {
            return Err(invalid());
        }
        Ok(())
    }
}

fn color(raw: &str) -> Option<u32> {
    let value = raw.strip_prefix('#')?;
    if !matches!(value.len(), 6 | 8) || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(&value[..6], 16).ok()
}

impl Artwork {
    /// Editor and displayed artwork use identical scale, anchor and offset rules.
    pub fn preview_placement(
        descriptor: &Value,
        style: Option<&Value>,
    ) -> Result<(f32, f32, f32, f32)> {
        let layer = Layer::deserialize(descriptor).map_err(|_| invalid())?;
        let style = style
            .map(Style::deserialize)
            .transpose()
            .map_err(|_| invalid())?;
        layer.placement(style.as_ref())
    }
}

impl Layer {
    fn placement(&self, extra: Option<&Style>) -> Result<(f32, f32, f32, f32)> {
        let r = &self.render;
        let [ax, ay] = r.anchor.unwrap_or([0.5, 0.5]);
        let alpha = r.opacity.unwrap_or(1.);
        let factor = r.scale.unwrap_or(1.);
        let [ox, oy] = extra.and_then(|s| s.offset).unwrap_or_default();
        let x = r.offset_x.unwrap_or_default();
        let y = r.offset_y.unwrap_or_default();
        if !(1..=4096).contains(&self.width)
            || !(1..=4096).contains(&self.height)
            || [ax, ay, alpha].iter().any(|v| !(0.0..=1.).contains(v))
            || !(0.05..=8.).contains(&factor)
            || x.abs() > 4096.
            || y.abs() > 4096.
        {
            return Err(invalid());
        }
        // Keep artwork inside its host region even if an otherwise valid
        // catalog was designed for a much larger canvas.
        let scale = (factor * extra.and_then(|s| s.scale).unwrap_or(1.)).clamp(0.05, 2.);
        let dx = (x + ox) / self.width as f32 + (0.5 - ax) * (scale - 1.);
        let dy = (y + oy) / self.height as f32 + (0.5 - ay) * (scale - 1.);
        Ok((scale, dx.clamp(-0.5, 0.5), dy.clamp(-0.5, 0.5), alpha))
    }
    fn animation<'a>(&'a self, files: &'a Resources) -> Option<(&'a str, &'a FileMeta)> {
        let key = self.animated_key.as_deref()?;
        let meta = files.get(key)?;
        (self.animated_format.as_deref() == Some("animated_webp")
            && meta.visual(key)
            && meta.mime == "image/webp"
            && meta.bytes <= 8 * MIB
            && meta.duration_ms > 0
            && self.width <= 1024
            && self.height <= 1024
            && (meta.width, meta.height) == (self.width, self.height))
            .then_some((key, meta))
    }
}

struct Painter<'a> {
    store: &'a PreviewStore,
    session: &'a Session,
    files: &'a Resources,
    motion: bool,
}

impl Painter<'_> {
    async fn load(&self, item: &Layer, edge: u32, extra: Option<&Style>) -> Result<Artwork> {
        let (scale, dx, dy, opacity) = item.placement(extra)?;
        let meta = self.files.get(&item.static_key).ok_or_else(invalid)?;
        if (meta.width, meta.height) != (item.width, item.height) {
            return Err(invalid());
        }
        let path = self
            .store
            .visual_image(self.session, &item.static_key, meta, edge)
            .await?;
        let animation = item.animation(self.files);
        let motion = if self.motion
            && let Some((key, meta)) = animation
        {
            self.store
                .visual_motion(self.session, key, meta.clone())
                .await
                .ok()
        } else {
            None
        };
        Ok(Artwork {
            path,
            width: item.width,
            height: item.height,
            scale,
            dx,
            dy,
            opacity,
            looping: item.render.looping,
            can_animate: animation.is_some(),
            motion,
        })
    }
}

impl PreviewStore {
    pub async fn decoration(&self, session: &Session, key: DecorationKey) -> Result<Decoration> {
        self.check_account(session)?;
        if key.asset_id <= 0 || key.revision < 0 {
            return Err(invalid());
        }
        let asset = session.asset(key.asset_id).await?;
        self.paint(session, key, asset).await
    }

    async fn paint(
        &self,
        session: &Session,
        key: DecorationKey,
        asset: Asset,
    ) -> Result<Decoration> {
        let base: Layer = parse(asset.asset)?;
        let (kind, style) = match asset.cosmetic {
            Some(raw) => {
                let c: Catalog = parse(raw)?;
                if key.revision != c.revision && !(key.revision == 0 && c.kind == "avatar") {
                    return Err(invalid());
                }
                (c.kind, c.style)
            }
            None if key.revision == 0 && asset.profile_cover => {
                ("profile_cover".into(), Style::default())
            }
            None if key.revision == 0 => ("avatar".into(), Style::default()),
            _ => return Err(invalid()),
        };
        style.validate(&kind, &base)?;
        let mut files = asset.resources;
        let primary = asset.static_file.ok_or_else(invalid)?;
        if files.len() > 10 || files.get(&base.static_key).is_some_and(|f| f != &primary) {
            return Err(invalid());
        }
        files.insert(base.static_key.clone(), primary);
        let painter = Painter {
            store: self,
            session,
            files: &files,
            motion: key.motion,
        };
        let edge = match kind.as_str() {
            "profile_cover" | "profile_background" | "ui_background" => 1280,
            "title" | "chat_bubble" => 640,
            _ => 160,
        };
        let base = painter.load(&base, edge, Some(&style)).await?;
        let mut layers = Vec::new();
        for item in &style.layers {
            if let Ok(layer) = painter.load(item, 160, None).await {
                layers.push(layer);
            }
        }
        let corner = if let Some(corner) = &style.corner {
            painter.load(corner, 160, None).await.ok()
        } else {
            None
        };
        let can_animate = base.can_animate || layers.iter().chain(&corner).any(|l| l.can_animate);
        let (padding, mut bubble_scale) = bubble_layout(
            style.text_box,
            [base.width, base.height],
            style.insets.unwrap_or_default(),
            style.padding.unwrap_or_default(),
        );
        let profile = kind == "profile_background";
        let size = [base.width, base.height];
        let insets = style.insets.or_else(|| profile.then(|| frame_insets(size)));
        if let Some(cuts) = insets {
            let grid = SliceGrid::new(
                size,
                cuts,
                style.fixed_regions.unwrap_or_default(),
                (!profile).then_some(bubble_scale),
            )
            .ok_or_else(invalid)?;
            bubble_scale = grid.unit;
        }
        Ok(Decoration {
            kind,
            base,
            layers,
            corner,
            can_animate,
            insets,
            fixed_regions: style.fixed_regions,
            frame_outset: profile.then_some(style.frame_outset.unwrap_or(16)),
            frame_outsets: profile.then(|| {
                style
                    .frame_outsets
                    .unwrap_or([style.frame_outset.unwrap_or(16); 4])
            }),
            padding: style.padding.map(|_| padding),
            bubble_scale,
            text_color: style.text_color.or(style.color).as_deref().and_then(color),
            link_color: style.link_color.as_deref().and_then(color),
            gradient: style.gradient.iter().filter_map(|c| color(c)).collect(),
        })
    }
}
