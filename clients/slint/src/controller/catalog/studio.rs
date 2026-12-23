//! Pure studio preview. Reuse decoded Slint images and the shared placement
//! rules. A changed key cannot display an unrelated cached or local layer.
use super::{json_object, text};
use crate::{
    ArtworkLayer, Skin, State, StudioArt, StudioDesign, StudioInput,
    media::ornaments::{grid_cuts, region_values},
    view,
};
use rble_desktop::{Artwork, BubbleTextBox, FixedRegions, bubble_layout, frame_insets};
use serde_json::Value;
use slint::{Model, ModelRc, SharedString, VecModel};

fn list<T: Clone + 'static>(values: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(values))
}

pub(super) fn key(asset: &Value) -> SharedString {
    let name = text(asset, "static_key");
    if name.is_empty() {
        return SharedString::default();
    }
    // Object keys cannot contain control characters.
    format!("{name}\n{}", text(asset, "animated_key")).into()
}

pub(super) fn keys(asset: &Value, style: &Value) -> ModelRc<SharedString> {
    list((0..=5).map(|i| key(slot(asset, style, i))).collect())
}

pub(super) fn slot<'a>(asset: &'a Value, style: &'a Value, index: i32) -> &'a Value {
    match index {
        0 => asset,
        1..=4 => &style["layers"][(index - 1) as usize],
        _ => &style["corner"],
    }
}

pub(super) fn remember(
    ui: &State,
    asset: &Value,
    style: &Value,
    uploaded: &Value,
    art: ArtworkLayer,
) {
    let id = key(uploaded);
    let used = keys(asset, style);
    let mut local = vec![StudioArt {
        key: id.clone(),
        art,
    }];
    local.extend(
        ui.get_catalog_local()
            .iter()
            .filter(|entry| entry.key != id && used.iter().any(|s| entry.key == s)),
    );
    // At most five unique drafts, keeping the most recently selected
    // animation first. If frames exceed the pool, keep a still.
    let mut budget = 16 * 1024 * 1024;
    for entry in &mut local {
        let pixels = entry
            .art
            .frames
            .iter()
            .map(|img| img.size().width * img.size().height)
            .sum::<u32>();
        if let Some(rest) = u32::checked_sub(budget, pixels * 4) {
            budget = rest;
        } else {
            entry.art.frames = ModelRc::default();
            entry.art.delays = ModelRc::default();
        }
    }
    ui.set_catalog_local(list(local));
}

fn raw(input: &StudioInput, asset: &Value) -> ArtworkLayer {
    let id = key(asset);
    if id.is_empty() {
        return ArtworkLayer::default();
    }
    if let Some(local) = input.local.iter().find(|v| v.key == id) {
        return local.art;
    }
    let Some(i) = input.originals.iter().position(|s| s == id) else {
        return ArtworkLayer::default();
    };
    match i {
        0 => input.remote.base.clone(),
        1..=4 => input.remote.layers.row_data(i - 1).unwrap_or_default(),
        _ => input.remote.corner.clone(),
    }
}

fn edges(value: &Value) -> Option<[u16; 4]> {
    serde_json::from_value(value.clone()).ok()
}
fn dimension(asset: &Value, name: &str) -> u32 {
    asset[name]
        .as_u64()
        .filter(|n| (1..=8192).contains(n))
        .unwrap_or_default() as u32
}
pub(super) fn glyph(asset: &Value, style: &Value) -> Option<BubbleTextBox> {
    let cell: BubbleTextBox = serde_json::from_value(style["text_box"].clone()).ok()?;
    cell.fits(dimension(asset, "width"), dimension(asset, "height"))
        .then_some(cell)
}

pub(super) fn set_glyph(
    asset: &Value,
    style: &mut Value,
    cell: Option<BubbleTextBox>,
) -> Result<(), &'static str> {
    let (w, h) = (dimension(asset, "width"), dimension(asset, "height"));
    let cell = cell.unwrap_or_else(|| BubbleTextBox::centered(w, h));
    let (padding, _) = cell.projection(w, h).ok_or("请把「字」放在气泡原图内")?;
    style["text_box"] = serde_json::json!(cell);
    style["padding"] = serde_json::json!(padding.map(|n| n.min(32)));
    Ok(())
}

// A replacement image can be smaller than the old caps. Keep the valid
// axis and all unrelated metadata (including the independent text padding).
pub(super) fn guides(asset: &Value, style: &Value, profile: bool) -> [u16; 4] {
    edges(&style["insets"]).unwrap_or_else(|| {
        if profile {
            frame_insets([dimension(asset, "width"), dimension(asset, "height")])
        } else {
            [0; 4]
        }
    })
}
pub(super) fn locks(style: &Value) -> Result<FixedRegions, &'static str> {
    if style["fixed_regions"].is_null() {
        return Ok(FixedRegions::default());
    }
    serde_json::from_value(style["fixed_regions"].clone())
        .map_err(|_| "请检查四角和四条边的固定范围")
}
pub(super) fn fit_guides(asset: &Value, style: &mut Value, profile: bool) {
    let Some(mut caps) = edges(&style["insets"]) else {
        return;
    };
    for (i, axis) in ["height", "width"].iter().enumerate() {
        let span = dimension(asset, axis);
        if span != 0 && u32::from(caps[i]) + u32::from(caps[i + 2]) >= span {
            caps[i] = (span / 4) as u16;
            caps[i + 2] = caps[i];
        }
    }
    style["insets"] = serde_json::json!(caps);
    if profile {
        return;
    }
    let cell = glyph(asset, style);
    let _ = set_glyph(asset, style, cell);
}

pub(super) fn frame(style: &Value) -> Result<([u16; 4], [bool; 2]), &'static str> {
    let legacy = match &style["frame_outset"] {
        Value::Null => 16,
        v => v
            .as_u64()
            .filter(|&n| n <= 48)
            .ok_or("边框外伸范围为 0 到 48 像素")? as u16,
    };
    let sides = if style["frame_outsets"].is_null() {
        [legacy; 4]
    } else {
        edges(&style["frame_outsets"])
            .filter(|s| s.iter().all(|&n| n <= 48))
            .ok_or("请按上、右、下、左填写 0 至 48 的外伸距离")?
    };
    let links: [bool; 2] = if style["frame_links"].is_null() {
        [false; 2]
    } else {
        serde_json::from_value(style["frame_links"].clone())
            .map_err(|_| "请检查左右、上下联动设置")?
    };
    if (links[0] && sides[1] != sides[3]) || (links[1] && sides[0] != sides[2]) {
        return Err("联动的两边应使用相同的外伸距离");
    }
    Ok((sides, links))
}

pub(super) fn validate(asset: &Value, style: &Value, kind: i32) -> Result<(), &'static str> {
    if !asset.is_null()
        && (key(asset).is_empty()
            || dimension(asset, "width") == 0
            || dimension(asset, "height") == 0)
    {
        return Err("请检查素材的静态图和原始尺寸");
    }
    if kind == 5 && style.get("text_color").is_some() && !hex(text(style, "text_color")) {
        return Err("资料卡文字色请使用 #RRGGBB 或 #RRGGBBAA");
    }
    if matches!(kind, 4 | 5) && !asset.is_null() {
        let size = [dimension(asset, "width"), dimension(asset, "height")];
        if (kind == 4 || !style["insets"].is_null()) && edges(&style["insets"]).is_none() {
            return Err("请填写上、右、下、左四个非负整数");
        }
        let caps = guides(asset, style, kind == 5);
        if !FixedRegions::default().fits(size, caps) {
            return Err("切线超出原图，请给中心保留至少 1 像素");
        }
        if !locks(style)?.fits(size, caps) {
            return Err("开启的边要有厚度，固定段两端各留至少 1 像素可拉伸区域");
        }
        if kind == 5 {
            frame(style)?;
        }
    }
    if kind == 4 {
        if !style["text_box"].is_null() && glyph(asset, style).is_none() {
            return Err("请把「字」放在气泡原图内");
        }
        if !edges(&style["padding"]).is_some_and(|p| p.iter().all(|v| *v <= 1024)) {
            return Err("请检查四个文字内边距，范围为 0 至 1024");
        }
        if !hex(text(style, "text_color")) || !hex(text(style, "link_color")) {
            return Err("文字色和链接色请使用 #RRGGBB 或 #RRGGBBAA");
        }
    }
    if style["layers"]
        .as_array()
        .is_some_and(|layers| layers.len() > 4)
    {
        return Err("头像框最多叠加四层素材");
    }
    for idx in 0..=5 {
        let item = slot(asset, style, idx);
        if !item.is_null() && Artwork::preview_placement(item, (idx == 0).then_some(style)).is_err()
        {
            return Err("请检查图层尺寸、缩放、锚点、偏移和透明度");
        }
    }
    Ok(())
}
pub(super) fn hex(value: &str) -> bool {
    matches!(value.len(), 7 | 9)
        && value.starts_with('#')
        && value.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
}

fn preview_layer(
    input: &StudioInput,
    asset: &Value,
    style: Option<&Value>,
    slices: crate::CutLines,
) -> ArtworkLayer {
    let layer = raw(input, asset);
    if layer.still.size().width == 0 {
        return layer;
    }
    let Ok((zoom, dx, dy, alpha)) = Artwork::preview_placement(asset, style) else {
        return ArtworkLayer::default();
    };
    ArtworkLayer {
        cuts: slices,
        zoom,
        dx,
        dy,
        alpha,
        looping: asset["render"]["looping"] == true,
        ..layer
    }
}

pub(super) fn design(input: StudioInput) -> StudioDesign {
    let mut issue = "";
    let wants_image = input.kind != 1 || input.illustrated;
    let asset = if !wants_image || input.asset.is_empty() {
        Value::Null
    } else {
        json_object(&input.asset).unwrap_or_else(|| {
            issue = "素材 JSON 不是有效对象";
            Value::Null
        })
    };
    let style = json_object(&input.style).unwrap_or_else(|| {
        issue = "样式 JSON 不是有效对象";
        Value::Null
    });
    if issue.is_empty()
        && let Err(reason) = validate(&asset, &style, input.kind)
    {
        issue = reason;
    }
    let focus = slot(&asset, &style, input.slot);
    let w = dimension(focus, "width") as i32;
    let h = dimension(focus, "height") as i32;
    let guides = guides(&asset, &style, input.kind == 5);
    let fixed = locks(&style).unwrap_or_default();
    let padding = edges(&style["padding"]).unwrap_or_default();
    let size = [dimension(&asset, "width"), dimension(&asset, "height")];
    let cell = glyph(&asset, &style);
    let box_ = cell.unwrap_or_else(|| BubbleTextBox::centered(size[0], size[1]));
    let (logical, scale) = bubble_layout(cell, size, guides, padding);
    let [top, right, bottom, left] = logical.map(i32::from);
    let ink = style["text_color"]
        .as_str()
        .or(style["color"].as_str())
        .unwrap_or("#172148");
    let link = style["link_color"].as_str().unwrap_or("#3949C4");
    let shade = |entry: Option<&Value>| {
        entry
            .and_then(Value::as_str)
            .map(|color| view::title_paint(color).ink)
            .unwrap_or_default()
    };
    let colors = style["gradient"].as_array();
    let layers = style["layers"].as_array().map_or(0, |v| v.len().min(4));
    let slices = if matches!(input.kind, 4 | 5) {
        grid_cuts(guides, size, (input.kind == 4).then_some(scale), fixed)
    } else {
        Default::default()
    };
    let base = preview_layer(&input, &asset, Some(&style), slices);
    let corner = preview_layer(&input, &style["corner"], None, Default::default());
    let extra = (0..layers)
        .map(|i| preview_layer(&input, &style["layers"][i], None, Default::default()))
        .collect::<Vec<_>>();
    let playable = base.frames.row_count() > 1
        || corner.frames.row_count() > 1
        || extra.iter().any(|l| l.frames.row_count() > 1);
    let (outsets, links) = frame(&style).unwrap_or(([16; 4], [false; 2]));
    let skin = Skin {
        base,
        corner,
        layers: list(extra),
        top,
        right,
        bottom,
        left,
        ink: view::title_paint(ink).ink,
        link: view::title_paint(link).ink,
        fade_from: shade(colors.and_then(|c| c.first())),
        fade_to: shade(colors.and_then(|c| c.last())),
        playable,
        loaded_motion: playable,
        frame_outset: i32::from(outsets.into_iter().max().unwrap_or(16)),
        frame_outsets: list(outsets.map(i32::from).to_vec()),
    };
    let render = &focus["render"];
    let mut raw = raw(&input, focus);
    raw.cuts = Default::default();
    raw.zoom = 1.;
    raw.dx = 0.;
    raw.dy = 0.;
    raw.alpha = 1.;
    StudioDesign {
        skin,
        raw,
        w,
        h,
        glyph_x: box_.x.into(),
        glyph_y: box_.y.into(),
        glyph_size: box_.size.into(),
        calibrated: cell.is_some(),
        layers: layers as i32,
        corner: style["corner"].is_object(),
        animated: focus["animated_key"].is_string(),
        looping: render["looping"] == true,
        scale: (render["scale"].as_f64().unwrap_or(1.) * 100.).round() as i32,
        opacity: (render["opacity"].as_f64().unwrap_or(1.) * 100.).round() as i32,
        dx: render["offset_x"].as_f64().unwrap_or_default().round() as i32,
        dy: render["offset_y"].as_f64().unwrap_or_default().round() as i32,
        insets: list(guides.map(i32::from).to_vec()),
        frame_links: list(links.to_vec()),
        fixed: region_values(fixed),
        lock_count: (fixed.corners.iter().filter(|v| **v).count()
            + fixed.edges.iter().flatten().count()) as i32,
        padding: list(padding.map(i32::from).to_vec()),
        ink: ink.into(),
        link: link.into(),
        issue: issue.into(),
    }
}
