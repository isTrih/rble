//! Apply only the field the operator touched. Advanced metadata (for
//! example duration, gradients and anchors) survives visual editing.
use super::{json_object, pretty, text};
use crate::State;
use serde_json::{Value, json};

pub(super) type Checked<T> = Result<T, &'static str>;

fn object(ui: &State) -> Checked<Value> {
    json_object(&ui.get_catalog_style()).ok_or("请先修正高级设置中的样式 JSON")
}

pub(super) fn image_only(style: &mut Value) {
    if let Some(map) = style.as_object_mut() {
        for key in [
            "text",
            "color",
            "text_color",
            "background_color",
            "gradient",
        ] {
            map.remove(key);
        }
    }
}
pub(super) fn title(style: &mut Value, label: &str, color: &str, background: &str) {
    style["background_color"] = if background.trim().is_empty() {
        Value::Null
    } else {
        json!(background.trim())
    };
    style["text"] = json!(label.trim());
    let hex = color.trim();
    if hex.is_empty() {
        if let Some(map) = style.as_object_mut() {
            map.remove("color");
            map.remove("text_color");
        }
    } else {
        let key = if style["text_color"].is_string() {
            "text_color"
        } else {
            "color"
        };
        style[key] = json!(hex);
    }
}

fn render(layer: &mut Value, field: &str, value: &str) -> Checked<()> {
    if !layer.is_object() {
        return Err("请先选择图层素材");
    }
    if layer["render"].is_null() {
        layer["render"] = json!({});
    }
    let render = layer["render"]
        .as_object_mut()
        .ok_or("渲染参数需要是 JSON 对象")?;
    let number = |min, max| {
        value
            .parse::<i32>()
            .ok()
            .filter(|n| (min..=max).contains(n))
            .ok_or("请输入范围内的整数")
    };
    match field {
        "scale" | "opacity" => {
            let n = if field == "scale" {
                number(5, 200)?
            } else {
                number(0, 100)?
            };
            render.insert(field.into(), json!(n as f64 / 100.));
        }
        "offset_x" | "offset_y" => {
            render.insert(field.into(), json!(number(-4096, 4096)?));
        }
        "looping" => {
            render.insert(field.into(), json!(value == "1"));
        }
        "reset" => {
            for k in ["scale", "offset_x", "offset_y", "opacity", "anchor"] {
                render.remove(k);
            }
        }
        _ => return Err("无法识别此渲染选项"),
    }
    Ok(())
}

fn layers(style: &mut Value) -> Checked<&mut Vec<Value>> {
    if style["layers"].is_null() {
        style["layers"] = json!([]);
    }
    style["layers"].as_array_mut().ok_or("头像框图层需要是数组")
}

pub(super) fn insert(style: &mut Value, index: i32, layer: Value) -> Checked<()> {
    if index == 5 {
        style["corner"] = layer;
        return Ok(());
    }
    let list = layers(style)?;
    if !(1..=4).contains(&index) || index as usize > list.len() + 1 {
        return Err("请选择有效的头像框图层");
    }
    if index as usize == list.len() + 1 {
        list.push(layer);
    } else {
        list[index as usize - 1] = layer;
    }
    Ok(())
}

fn tune_frame(style: &mut Value, field: &str, value: &str) -> Checked<()> {
    let (mut sides, mut links) = super::studio::frame(style)?;
    let (name, raw) = field.split_once('.').ok_or("请选择有效方向")?;
    let side = raw.parse::<usize>().map_err(|_| "请选择有效方向")?;
    match name {
        "frame_links" if side < 2 => {
            links[side] = !links[side];
            if links[side] {
                if side == 0 {
                    sides[1] = sides[3];
                } else {
                    sides[2] = sides[0];
                }
            }
        }
        "frame_outsets" if side < 4 => {
            let distance = value
                .parse::<u16>()
                .ok()
                .filter(|&n| n <= 48)
                .ok_or("请输入 0 到 48")?;
            sides[side] = distance;
            if links[usize::from(side % 2 == 0)] {
                sides[(side + 2) % 4] = distance;
            }
        }
        _ => return Err("请选择有效方向"),
    }
    style["frame_outset"] = json!(sides.iter().max());
    style["frame_outsets"] = json!(sides);
    style["frame_links"] = json!(links);
    Ok(())
}

pub(super) fn tune(ui: &State, field: &str, value: &str) -> Checked<()> {
    let mut style = object(ui)?;
    let index = ui.get_catalog_slot();
    let kind = ui.get_catalog_kind();
    if field == "read-title" {
        if kind == 1 {
            ui.set_catalog_title(text(&style, "text").into());
            ui.set_catalog_background(text(&style, "background_color").into());
            ui.set_catalog_color(
                style["text_color"]
                    .as_str()
                    .or(style["color"].as_str())
                    .unwrap_or_default()
                    .into(),
            );
        }
        return Ok(());
    }
    if field == "title" && kind == 1 {
        title(
            &mut style,
            &ui.get_catalog_title(),
            &ui.get_catalog_color(),
            &ui.get_catalog_background(),
        );
    } else if matches!(field, "earlier" | "later" | "delete") {
        if index == 5 && kind == 4 && field == "delete" {
            style["corner"] = Value::Null;
            ui.set_catalog_slot(0);
        } else if kind == 3 && (1..=4).contains(&index) {
            let list = layers(&mut style)?;
            let from = index as usize - 1;
            if from >= list.len() {
                ui.set_catalog_slot(0);
                return Ok(());
            }
            if field == "delete" {
                list.remove(from);
                ui.set_catalog_slot(0);
            } else {
                let next = if field == "earlier" {
                    index - 1
                } else {
                    index + 1
                };
                if !(1..=4).contains(&next) || next as usize > list.len() {
                    return Ok(());
                }
                list.swap(from, next as usize - 1);
                ui.set_catalog_slot(next);
            }
        }
    } else if kind == 4 && field == "glyph" {
        let asset = json_object(&ui.get_catalog_asset()).ok_or("请先选择气泡素材")?;
        let cell = if value.is_empty() {
            None
        } else {
            let [x, y, size]: [u16; 3] =
                serde_json::from_str(value).map_err(|_| "请检查字框位置和大小")?;
            Some(rble_desktop::BubbleTextBox { x, y, size })
        };
        super::studio::set_glyph(&asset, &mut style, cell)?;
    } else if (kind == 4 && matches!(field, "text_color" | "link_color"))
        || (kind == 5 && field == "text_color")
    {
        style[field] = json!(value.trim());
    } else if kind == 5
        && (field.starts_with("frame_outsets.") || field.starts_with("frame_links."))
    {
        tune_frame(&mut style, field, value)?;
    } else if matches!(kind, 4 | 5) && field.starts_with("lock.") {
        let mut fixed = super::studio::locks(&style)?;
        let index = field[5..].parse::<usize>().map_err(|_| "请选择固定区域")?;
        match index {
            0..=3 => fixed.corners[index] = !fixed.corners[index],
            4..=7 => {
                let edge = &mut fixed.edges[index - 4];
                *edge = if value.is_empty() {
                    edge.is_none().then_some([300, 700])
                } else {
                    Some(serde_json::from_str(value).map_err(|_| "请检查边的固定范围")?)
                };
            }
            _ => return Err("请选择固定区域"),
        }
        style["fixed_regions"] = json!(fixed);
    } else if matches!(kind, 4 | 5)
        && let Some((axis, side)) = field.split_once('.')
        && (axis == "insets" || (kind == 4 && axis == "padding" && style["text_box"].is_null()))
    {
        let side = side
            .parse::<usize>()
            .ok()
            .filter(|i| *i < 4)
            .ok_or("请选择有效方向")?;
        let n = value
            .parse::<u16>()
            .ok()
            .filter(|n| *n <= if axis == "insets" { 8191 } else { 32 })
            .ok_or("请输入有效的边距")?;
        let mut edges: [u16; 4] = if kind == 5 {
            let asset = json_object(&ui.get_catalog_asset()).ok_or("请先选择边框素材")?;
            super::studio::guides(&asset, &style, true)
        } else {
            serde_json::from_value(style[axis].clone()).unwrap_or_default()
        };
        edges[side] = n;
        style[axis] = json!(edges);
    } else if index == 0 {
        let mut asset = json_object(&ui.get_catalog_asset()).ok_or("请先选择有效素材")?;
        render(&mut asset, field, value)?;
        ui.set_catalog_asset(pretty(&asset));
        return Ok(());
    } else if index == 5 && kind == 4 {
        render(&mut style["corner"], field, value)?;
    } else if (1..=4).contains(&index) && kind == 3 {
        let layer = layers(&mut style)?
            .get_mut(index as usize - 1)
            .ok_or("请先选择图层素材")?;
        render(layer, field, value)?;
    }
    ui.set_catalog_style(pretty(&style));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::studio;
    use super::*;
    #[test]
    fn visual_changes_preserve_advanced_metadata_and_original_layer_order() {
        let mut style =
            json!({"text_color":"#aaaaaa","color":"#000000","gradient":["#000000","#FFFFFF"]});
        title(&mut style, "⭐ 队长", "#ffffff", "#003366");
        assert_eq!(style["background_color"], "#003366");
        assert_eq!(style["text_color"], "#ffffff");
        assert_eq!(style["color"], "#000000");
        assert_eq!(style["gradient"][1], "#FFFFFF");
        image_only(&mut style);
        assert_eq!(style, json!({}));
        let mut art = json!({"static_key":"a","render":{"looping":true,"duration_ms":600,"anchor":[0.3,0.5]}});
        render(&mut art, "opacity", "38").unwrap();
        render(&mut art, "offset_x", "-15").unwrap();
        assert_eq!(art["render"]["opacity"], 0.38);
        assert_eq!(art["render"]["anchor"][0], 0.3);
        assert!(render(&mut art, "opacity", "101").is_err());
        render(&mut art, "reset", "").unwrap();
        assert_eq!(art["render"], json!({"duration_ms":600,"looping":true}));
        insert(&mut style, 1, art.clone()).unwrap();
        assert!(insert(&mut style, 3, art.clone()).is_err());
        insert(&mut style, 2, json!({"static_key":"b"})).unwrap();
        insert(&mut style, 1, json!({"static_key":"c"})).unwrap();
        assert_eq!(style["layers"][1]["static_key"], "b");
        assert!(insert(&mut json!({"layers":false}), 1, art).is_err());
    }

    #[test]
    fn replacing_small_art_only_refits_the_invalid_axis() {
        let mut style = json!({"insets":[12,5,12,4],"padding":[8,12,8,12],"color":"#394CC2"});
        super::super::studio::fit_guides(&json!({"width":96,"height":21}), &mut style, false);
        assert_eq!(style["insets"], json!([5, 5, 5, 4]));
        assert_eq!(style["color"], "#394CC2");
        assert_eq!(style["text_box"], json!({"x":44,"y":6,"size":8}));
        let before = style.clone();
        let cell = rble_desktop::BubbleTextBox {
            x: 10,
            y: 1,
            size: 18,
        };
        studio::set_glyph(&json!({"width":96,"height":21}), &mut style, Some(cell)).unwrap();
        assert_eq!(style["insets"], before["insets"]);
        assert_eq!(style["padding"], json!([1, 32, 2, 9]));
        assert!(
            studio::set_glyph(&json!({"width":12,"height":21}), &mut style, Some(cell)).is_err()
        );
    }

    #[test]
    fn frame_edges_upgrade_legacy_styles_and_link_axes_independently() {
        let mut style = json!({"frame_outset":14});
        tune_frame(&mut style, "frame_outsets.3", "21").unwrap();
        assert_eq!(style["frame_outsets"], json!([14, 14, 14, 21]));
        tune_frame(&mut style, "frame_links.0", "").unwrap();
        tune_frame(&mut style, "frame_outsets.1", "11").unwrap();
        tune_frame(&mut style, "frame_links.1", "").unwrap();
        tune_frame(&mut style, "frame_outsets.2", "5").unwrap();
        assert_eq!(style["frame_outsets"], json!([5, 11, 5, 11]));
        tune_frame(&mut style, "frame_links.1", "").unwrap();
        tune_frame(&mut style, "frame_outsets.0", "38").unwrap();
        assert_eq!(style["frame_outsets"], json!([38, 11, 5, 11]));
        assert_eq!(style["frame_outset"], 38);
        assert!(tune_frame(&mut style, "frame_outsets.2", "49").is_err());
    }

    #[test]
    fn nine_slice_requires_a_nonempty_center_and_both_colors() {
        let mut style = super::super::style("chat_bubble");
        let art = json!({"static_key":"asset","width":64,"height":32,"render":{}});
        assert!(studio::validate(&art, &style, 4).is_ok());
        style["insets"] = json!([16, 1, 16, 1]);
        assert!(studio::validate(&art, &style, 4).is_err());
        style["insets"] = json!([0, 0, 0, 0]);
        style["link_color"] = json!("#bad");
        assert!(studio::validate(&art, &style, 4).is_err());
    }
}
