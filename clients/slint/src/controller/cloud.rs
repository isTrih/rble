use super::{Controller, ListRow, State};
use rble_desktop::{Appearance, Command, Operation, config::Snapshot};
use serde_json::{Value, json};
use slint::{ComponentHandle, ModelRc, VecModel};

#[derive(Default)]
pub(super) struct Editor {
    pub(super) pending: Option<u32>,
}
fn omit_nulls(value: &mut Value) {
    if let Value::Object(map) = value {
        map.retain(|_, v| !v.is_null());
        map.values_mut().for_each(omit_nulls);
    }
}

fn error(ui: &State<'_>, msg: &str) {
    ui.set_error(true);
    ui.set_message(msg.into());
}
fn parse(text: &str) -> Result<Vec<Value>, String> {
    let rules = serde_json::from_str::<Vec<Value>>(text).map_err(|e| {
        format!(
            "请检查规则列表第 {} 行、第 {} 列的 JSON。",
            e.line(),
            e.column()
        )
    })?;
    if rules.len() > 128
        || rules
            .iter()
            .any(|v| !v["id"].is_string() || !v["target"].is_object() || !v["settings"].is_object())
    {
        return Err("每条规则都需要标识、生效对象和设置，最多 128 条。".into());
    }
    Ok(rules)
}
fn member(value: &str) -> Option<i64> {
    value
        .trim()
        .parse()
        .ok()
        .filter(|n| (1_000_000_000..2_000_000_000).contains(n))
}
fn reset_form(ui: &State<'_>) {
    ui.set_config_id("".into());
    ui.set_config_color("".into());
    ui.set_config_welcome("".into());
    ui.set_config_preset(0);
    ui.set_config_scope(0);
}
fn add(ui: &State<'_>, rules: &mut Vec<Value>) -> Result<(), String> {
    let id = ui.get_config_id().trim().to_owned();
    if id.is_empty()
        || id.len() > 48
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        || rules.len() >= 128
        || rules.iter().any(|v| v["id"] == id)
    {
        return Err("请输入唯一的规则标识，使用字母、数字、点、下划线或连字符。".into());
    }
    let kind = ui.get_config_scope();
    let target = match kind {
        0 => json!({"kind":"global"}),
        1..=4 => {
            let platform = ["windows", "macos", "android", "ios"][(kind - 1) as usize];
            json!({"kind":"platform","platform":platform})
        }
        5 | 6 => {
            let user = member(&ui.get_config_user()).ok_or("请填写正确的成员 ID。")?;
            if kind == 6 {
                let device = ui.get_config_device();
                if device.is_empty() {
                    return Err("请填写设备 ID。".into());
                }
                json!({"kind":"device","account":user,"device_id":device.as_str()})
            } else {
                json!({"kind":"user","account":user})
            }
        }
        _ => return Err("请选择生效范围。".into()),
    };
    let mut values = json!({});
    let welcome = ui.get_config_welcome();
    let color = ui.get_config_color();
    if !welcome.is_empty() {
        values["welcome"] = json!(welcome.as_str());
    }
    if !color.is_empty() {
        values["colors"] = json!({"accent":color.as_str()});
    }
    if let Some(name) =
        ["default", "mint", "sunset"].get(ui.get_config_preset().wrapping_sub(1) as usize)
    {
        values["icon"] =
            json!({"preset_icon_id":name,"min_icon_pack_version":if *name=="default"{1}else{2}});
    }
    rules.push(json!({"id":id,"target":target,"priority":0,"rollout":10000,"settings":values}));
    reset_form(ui);
    Ok(())
}
impl Editor {
    pub(super) fn clear(&mut self, ui: &State<'_>) {
        self.pending = None;
        ui.set_config_busy(false);
        ui.set_config_text("".into());
        ui.set_config_saved("".into());
        ui.set_config_revision("".into());
        ui.set_config_result("".into());
        ui.set_config_sample("".into());
        ui.set_config_icon(slint::Image::default());
        ui.set_config_confirm("".into());
        ui.set_config_device("".into());
        ui.set_config_user("".into());
        ui.set_config_history(ModelRc::default());
        reset_form(ui);
    }
    pub(super) fn reply(&mut self, ui: &State<'_>, request: u32, data: Option<Value>) {
        if self.pending != Some(request) {
            return;
        }
        self.pending = None;
        ui.set_config_busy(false);
        if !ui.get_can_configure() {
            return;
        }
        let Some(data) = data else {
            return;
        };
        if let Some(preview) = data.get("snapshot") {
            let Some(look) = serde_json::from_value::<Snapshot>(preview.clone())
                .ok()
                .and_then(|s| Appearance::preview(&s))
            else {
                return error(ui, "预览校验失败，请刷新后重试。");
            };
            let color = |rgb: u32| slint::Color::from_argb_encoded(0xff00_0000 | rgb);
            ui.set_config_accent(color(look.accent.unwrap_or(0x515be2)));
            ui.set_config_tint(color(look.tint.unwrap_or(0xe7e9ff)));
            ui.set_config_icon(super::artwork::icon(&look).0);
            ui.set_config_sample(if look.welcome.is_empty() {
                "Rble".into()
            } else {
                look.welcome.into()
            });
            let mut values = preview["settings"].clone();
            omit_nulls(&mut values);
            let names = data["matched"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>();
            let selected = if names.is_empty() {
                "内置默认".into()
            } else {
                names.join(" → ")
            };
            ui.set_config_result(
                format!(
                    "{selected}\n\n{}",
                    serde_json::to_string_pretty(&values).unwrap_or_default()
                )
                .into(),
            );
            return;
        }
        let (Some(rev), Some(rules)) = (data["revision"].as_u64(), data["rules"].as_array()) else {
            return;
        };
        let raw = serde_json::to_string_pretty(rules).unwrap_or_default();
        ui.set_config_text(raw.as_str().into());
        ui.set_config_saved(raw.into());
        ui.set_config_result("".into());
        ui.set_config_revision(rev.to_string().into());
        reset_form(ui);
        let history = data["history"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v["revision"].as_u64())
            .chain([0])
            .filter(|v| *v < rev)
            .map(|v| ListRow {
                key: v.to_string().into(),
                title: if v == 0 {
                    "内置默认".into()
                } else {
                    format!("版本 {v}").into()
                },
                ..Default::default()
            })
            .collect::<Vec<_>>();
        ui.set_config_history(ModelRc::new(VecModel::from(history)));
    }
}
impl Controller {
    pub fn config_action(&mut self, action: &str) {
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        if !ui.get_can_configure() || ui.get_panel() != 8 || ui.get_config_busy() {
            return;
        }
        let confirmed = action == "confirm";
        let choice = ui.get_config_confirm();
        let op = if confirmed { choice.as_str() } else { action };
        ui.set_config_confirm("".into());
        ui.set_message("".into());
        ui.set_error(false);
        let revision = ui.get_config_revision().parse::<u64>().unwrap_or(0);
        let command = match op {
            "load" if !ui.get_config_dirty() || confirmed => Operation::ClientConfig,
            "load" => {
                ui.set_config_confirm("load".into());
                return;
            }
            "add" | "format" | "preview" | "publish" => {
                let mut rules = match parse(&ui.get_config_text()) {
                    Ok(v) => v,
                    Err(msg) => return error(&ui, &msg),
                };
                if op == "format" || op == "add" {
                    if op == "add"
                        && let Err(msg) = add(&ui, &mut rules)
                    {
                        return error(&ui, &msg);
                    }
                    ui.set_config_text(
                        serde_json::to_string_pretty(&rules)
                            .unwrap_or_default()
                            .into(),
                    );
                    ui.set_config_result("".into());
                    return;
                }
                if !ui.get_config_id().is_empty()
                    || !ui.get_config_welcome().is_empty()
                    || !ui.get_config_color().is_empty()
                    || ui.get_config_preset() != 0
                {
                    return error(&ui, "请先添加新规则，或清空上面的输入。");
                }
                if op == "preview" {
                    let mut body = json!({"rules":rules});
                    let target = ui.get_config_user();
                    let device = ui.get_config_device();
                    if ui.get_can_preview_others() && !device.is_empty() {
                        let Some(id) = member(&target) else {
                            return error(&ui, "请同时填写成员和设备 ID。");
                        };
                        body["account"] = json!(id);
                        body["device_id"] = json!(device.as_str());
                    } else if ui.get_can_preview_others() && !target.is_empty() {
                        return error(&ui, "请填写设备 ID，或清空成员 ID 预览本机。");
                    }
                    Operation::PreviewConfig { body }
                } else if !confirmed {
                    ui.set_config_confirm("publish".into());
                    return;
                } else {
                    Operation::PublishConfig {
                        body: json!({"expected_revision":revision,"rules":rules}),
                    }
                }
            }
            value if value.parse::<u64>().is_ok_and(|r| r < revision) => {
                if !confirmed {
                    ui.set_config_confirm(value.into());
                    return;
                }
                Operation::RestoreConfig {
                    expected_revision: revision,
                    revision: value.parse().unwrap(),
                }
            }
            _ => return,
        };
        self.admin_serial = self.admin_serial.wrapping_add(1);
        let request = self.admin_serial;
        if self.desktop.dispatch(Command::Manage {
            request,
            action: Box::new(command),
        }) {
            self.cloud.pending = Some(request);
            ui.set_config_busy(true);
        } else {
            error(&ui, "操作未送出，请稍后重试。");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editor_rejects_non_rules_and_preserves_resets() {
        assert!(parse("{}").is_err() && parse("[{}]").is_err());
        let value =
            parse(r#"[{"id":"all","target":{"kind":"global"},"settings":{"welcome":null}}]"#)
                .unwrap();
        assert!(value[0]["settings"].get("welcome").unwrap().is_null());
        assert!(member("2000000000").is_none());
        assert!(member("1000000000").is_some());
    }
}
