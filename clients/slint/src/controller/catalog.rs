//! Permission-scoped catalog. File contents stay on the upload worker.
//! Confirmations keep the exact reviewed target and operation.
use super::{Controller, State};
use crate::{ListRow, WardrobeRow};
use rble_desktop::{AdminList, Command, ImportedCosmetic, MediaAction, Operation};
use serde_json::{Value, json};
use slint::{ComponentHandle, Image, ModelRc, VecModel};
use std::{
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

const KINDS: [(&str, &str); 7] = [
    ("badge", "徽章"),
    ("title", "头衔"),
    ("avatar", "头像"),
    ("avatar_frame", "头像框"),
    ("chat_bubble", "聊天气泡"),
    ("profile_background", "资料卡背景"),
    ("ui_background", "界面背景"),
];

#[derive(Default)]
pub(super) struct Catalog {
    pub(super) pending: Option<u32>,
    pub(super) upload: Option<String>,
    entries: Vec<Value>,
    member: Option<u64>,
    cursor: u64,
    more: bool,
    editing: Option<u64>,
    review: Option<(Operation, Option<u64>)>,
    after_write: Option<Option<u64>>,
}

fn number(s: &str) -> Option<u64> {
    s.trim()
        .parse()
        .ok()
        .filter(|id| (1..=9_007_199_254_740_991).contains(id))
}
fn id(v: &Value) -> u64 {
    v.get("grant_id")
        .unwrap_or(&v["id"])
        .as_u64()
        .unwrap_or_default()
}
fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}
fn key(v: &Value) -> slint::SharedString {
    if v["text_only"] == true || v.get("asset").is_some_and(Value::is_null) {
        return Default::default();
    }
    if v["active"] == false || !v["asset_id"].is_u64() || !v["revision"].is_u64() {
        return Default::default();
    }
    format!("{}/{}", v["asset_id"], v["revision"]).into()
}
fn style(kind: &str) -> Value {
    match kind {
        "title" => json!({"text":"头衔"}),
        "chat_bubble" => json!({"insets":[8,8,8,8],"padding":[8,16,8,12],
            "text_color":"#172148","link_color":"#3949C4"}),
        _ => json!({}),
    }
}
fn json_object(s: &str) -> Option<Value> {
    serde_json::from_str::<Value>(s)
        .ok()
        .filter(Value::is_object)
}
fn pretty(data: &Value) -> slint::SharedString {
    serde_json::to_string_pretty(data)
        .unwrap_or_default()
        .into()
}

impl Catalog {
    pub(super) fn clear(&mut self, ui: &State<'_>) {
        *self = Self::default();
        ui.set_catalog_rows(ModelRc::default());
        ui.set_catalog_member("".into());
        ui.set_catalog_target("".into());
        ui.set_catalog_days("".into());
        ui.set_catalog_busy(false);
        ui.set_catalog_uploading(false);
        ui.set_catalog_confirm("".into());
        ui.set_catalog_more(false);
        self.close_editor(ui);
    }
    fn close_editor(&mut self, ui: &State<'_>) {
        self.editing = None;
        ui.set_catalog_edit(false);
        ui.set_catalog_advanced(false);
        ui.set_catalog_edit_key("".into());
        ui.set_catalog_existing(false);
        ui.set_catalog_asset("".into());
        ui.set_catalog_name("".into());
        ui.set_catalog_detail("".into());
        ui.set_catalog_style("".into());
        ui.set_catalog_title("".into());
        ui.set_catalog_color("".into());
        ui.set_catalog_illustrated(false);
        ui.set_catalog_summary("".into());
        ui.set_catalog_preview(Image::default());
    }
    fn picture(ui: &State<'_>, asset: &Value) {
        ui.set_catalog_asset(pretty(asset));
        ui.set_catalog_summary(
            format!(
                "{} × {} · {}",
                asset["width"],
                asset["height"],
                if asset["animated_key"].is_string() {
                    "含动效"
                } else {
                    "静态"
                }
            )
            .into(),
        );
    }
    pub(super) fn uploaded(&mut self, ui: &State<'_>, art: Option<Box<ImportedCosmetic>>) {
        self.upload = None;
        ui.set_catalog_uploading(false);
        if let Some(art) = art
            && ui.get_catalog_edit()
            && ui.get_can_catalog()
        {
            Self::picture(ui, &art.asset);
            ui.set_catalog_edit_key("".into());
            ui.set_catalog_preview(
                art.preview
                    .and_then(|path| Image::load_from_path(&path).ok())
                    .unwrap_or_default(),
            );
        }
    }
    fn edit(&mut self, ui: &State<'_>, item: Option<Value>) {
        self.close_editor(ui);
        let existing = item.is_some();
        let item = item.unwrap_or_else(|| json!({"kind":"badge","active":true,"style":{}}));
        let Some(i) = KINDS.iter().position(|k| k.0 == text(&item, "kind")) else {
            return;
        };
        self.editing = item["id"].as_u64();
        ui.set_catalog_existing(existing);
        ui.set_catalog_kind(i as i32);
        ui.set_catalog_edit_key(key(&item));
        ui.set_catalog_name(text(&item, "name").into());
        ui.set_catalog_detail(text(&item, "description").into());
        ui.set_catalog_order(
            item["sort_order"]
                .as_i64()
                .unwrap_or_default()
                .to_string()
                .into(),
        );
        ui.set_catalog_active(item["active"] == true);
        ui.set_catalog_style(pretty(&item["style"]));
        ui.set_catalog_title(text(&item["style"], "text").into());
        let style = &item["style"];
        ui.set_catalog_color(
            style["text_color"]
                .as_str()
                .or(style["color"].as_str())
                .unwrap_or_default()
                .into(),
        );
        if item["asset"].is_object() {
            ui.set_catalog_illustrated(true);
            Self::picture(ui, &item["asset"]);
        }
        ui.set_catalog_edit(true);
    }
    fn operation(&self, ui: &State<'_>) -> Option<Operation> {
        let kind = KINDS.get(ui.get_catalog_kind() as usize)?.0;
        let asset = if kind == "title" && !ui.get_catalog_illustrated() {
            Value::Null
        } else {
            json_object(&ui.get_catalog_asset())?
        };
        let mut style = json_object(&ui.get_catalog_style())?;
        if kind == "title" {
            style["text"] = json!(ui.get_catalog_title().trim());
            let hex = ui.get_catalog_color();
            let hex = hex.trim();
            if !hex.is_empty()
                && !(matches!(hex.len(), 7 | 9)
                    && hex.starts_with('#')
                    && hex.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit))
            {
                return None;
            }
            style["color"] = json!((!hex.is_empty()).then_some(hex));
            style["text_color"] = Value::Null;
        }
        let sort = ui.get_catalog_order().trim().parse::<i32>().ok()?;
        let body = json!({"kind":kind,"name":ui.get_catalog_name().trim(),"description":ui.get_catalog_detail().trim(),
            "sort_order":sort,"active":ui.get_catalog_active(),"asset":asset,"style":style});
        Some(Operation::Cosmetic {
            id: self.editing,
            body,
        })
    }
    fn render(&self, ui: &State<'_>) {
        let rows = self
            .entries
            .iter()
            .map(|v| {
                let title = text(v, "name");
                let slot = KINDS
                    .iter()
                    .find(|k| k.0 == text(v, "kind"))
                    .map_or("装扮", |k| k.1);
                let active = v["active"] != false;
                let state = if self.member.is_some() {
                    v["expires_at"]
                        .as_i64()
                        .map(|t| format!("{} 到期", crate::view::stamp(t)))
                        .unwrap_or_else(|| "长期".into())
                } else if active {
                    "已上架".into()
                } else {
                    "已下架".into()
                };
                WardrobeRow {
                    earlier: false,
                    later: false,
                    art: key(v),
                    item: ListRow {
                        key: id(v).to_string().into(),
                        title: title.into(),
                        subtitle: format!("{slot} · {state} · #{}", id(v)).into(),
                        active,
                        ..Default::default()
                    },
                }
            })
            .collect::<Vec<_>>();
        ui.set_catalog_rows(ModelRc::new(VecModel::from(rows)));
        ui.set_catalog_member(
            self.member
                .map(|id| id.to_string())
                .unwrap_or_default()
                .into(),
        );
        ui.set_catalog_more(self.more);
    }
}

impl Controller {
    fn dispatch_catalog(&mut self, op: Operation) {
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        self.admin_serial = self.admin_serial.wrapping_add(1);
        let request = self.admin_serial;
        if self.desktop.dispatch(Command::Manage {
            request,
            action: Box::new(op),
        }) {
            self.catalog.pending = Some(request);
            ui.set_catalog_busy(true);
        } else {
            self.admin_error("操作未送出，请稍后重试。");
        }
    }
    fn list_catalog(&mut self, member: Option<u64>, next: bool) {
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        let resource = if member.is_some() {
            AdminList::Grants
        } else if ui.get_can_catalog() {
            AdminList::Cosmetics
        } else {
            AdminList::Catalog
        };
        if !next {
            self.catalog.entries.clear();
            self.catalog.cursor = 0;
            self.catalog.member = member;
            self.catalog.more = false;
            self.catalog.render(&ui);
        }
        self.catalog.after_write = None;
        self.dispatch_catalog(Operation::List {
            resource,
            cursor: self.catalog.cursor,
            q: String::new(),
            user: member,
        });
    }
    pub(super) fn catalog_reply(&mut self, data: Option<Value>) {
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        self.catalog.pending = None;
        ui.set_catalog_busy(false);
        let target = self.catalog.after_write.take();
        let Some(data) = data else { return };
        if let Some(member) = target {
            self.catalog.close_editor(&ui);
            self.list_catalog(member, false);
            return;
        }
        let field = if self.catalog.member.is_some() {
            "grants"
        } else {
            "items"
        };
        let Some(page) = data[field].as_array() else {
            return;
        };
        self.catalog.more = page.len() == 50;
        for item in page {
            if id(item) > self.catalog.cursor {
                self.catalog.cursor = id(item);
                self.catalog.entries.push(item.clone());
            }
        }
        self.catalog.render(&ui);
    }
    pub(super) fn upload_art(&mut self, path: PathBuf) {
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        self.admin_serial = self.admin_serial.wrapping_add(1);
        let request = format!("catalog-{}", self.admin_serial);
        let action = MediaAction::Cosmetic {
            request: request.clone(),
            path,
        };
        if self.desktop.dispatch(Command::Media {
            action: Box::new(action),
        }) {
            self.catalog.upload = Some(request);
            ui.set_catalog_uploading(true);
        } else {
            self.admin_error("请稍后重试。");
        }
    }
    pub(super) fn clear_catalog(&mut self) {
        if let Some(request) = self.catalog.upload.take() {
            self.dispatch(Command::Media {
                action: Box::new(MediaAction::Cancel { request }),
            });
        }
        if let Some(window) = &self.admin {
            self.catalog.clear(&window.global::<State>());
        }
    }
    pub fn catalog_action(&mut self, action: &str, value: &str) {
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        if ui.get_panel() != 11
            || !(ui.get_can_catalog() || ui.get_can_grant())
            || ui.get_catalog_busy()
        {
            return;
        }
        if action == "cancel-upload" {
            if let Some(request) = self.catalog.upload.take() {
                self.dispatch(Command::Media {
                    action: Box::new(MediaAction::Cancel { request }),
                });
                ui.set_catalog_uploading(false);
            }
            return;
        }
        if ui.get_catalog_uploading() {
            return;
        }
        ui.set_message("".into());
        ui.set_error(false);
        if self.catalog.review.is_some() {
            if !matches!(action, "confirm" | "cancel") {
                return;
            }
            ui.set_catalog_confirm("".into());
            if let Some((operation, member)) = self.catalog.review.take()
                && action == "confirm"
            {
                self.catalog.after_write = Some(member);
                self.dispatch_catalog(operation);
            }
            return;
        }
        if ui.get_catalog_edit() && !matches!(action, "save" | "kind" | "back") {
            return;
        }
        if !ui.get_catalog_edit() && matches!(action, "kind" | "back") {
            return;
        }
        if matches!(action, "new" | "edit") {
            self.admin_serial = self.admin_serial.wrapping_add(1);
        }
        let item = number(value)
            .and_then(|target| self.catalog.entries.iter().find(|row| id(row) == target))
            .cloned();
        let review = match action {
            "load" if !ui.get_catalog_edit() => return self.list_catalog(None, false),
            "refresh" if !ui.get_catalog_edit() => {
                return self.list_catalog(self.catalog.member, false);
            }
            "more" if self.catalog.more => return self.list_catalog(self.catalog.member, true),
            "holdings" if ui.get_can_grant() => {
                let Some(member) = number(&ui.get_catalog_target()) else {
                    return self.admin_error("请填写成员 ID。");
                };
                return self.list_catalog(Some(member), false);
            }
            "self" if ui.get_can_grant() => {
                ui.set_catalog_target(self.account_id.to_string().into());
                return;
            }
            "new" if ui.get_can_catalog() && self.catalog.member.is_none() => {
                return self.catalog.edit(&ui, None);
            }
            "edit" if ui.get_can_catalog() && self.catalog.member.is_none() && item.is_some() => {
                return self.catalog.edit(&ui, item);
            }
            "kind" if !ui.get_catalog_existing() => {
                if let Some((kind, _)) = KINDS.get(ui.get_catalog_kind() as usize) {
                    ui.set_catalog_style(pretty(&style(kind)));
                    ui.set_catalog_title("".into());
                    ui.set_catalog_color("#394CC2".into());
                    ui.set_catalog_illustrated(!ui.get_catalog_asset().is_empty());
                }
                return;
            }
            "back" => return self.catalog.close_editor(&ui),
            "save" if ui.get_can_catalog() && ui.get_catalog_edit() => {
                let Some(operation) = self.catalog.operation(&ui) else {
                    return self.admin_error("请检查素材、排序和样式参数。");
                };
                if !ui.get_catalog_active() && self.catalog.editing.is_some() {
                    (
                        operation,
                        None,
                        "下架后会让所有佩戴者立即卸下，确认保存？".to_string(),
                    )
                } else {
                    self.catalog.after_write = Some(None);
                    return self.dispatch_catalog(operation);
                }
            }
            "grant" if ui.get_can_grant() && self.catalog.member.is_none() => {
                let Some(member) = number(&ui.get_catalog_target()) else {
                    return self.admin_error("请填写成员 ID。");
                };
                let Some(item) = item.filter(|it| it["active"] == true) else {
                    return;
                };
                let days = ui.get_catalog_days();
                let (expiry, note) = if days.trim().is_empty() {
                    (None, "长期".into())
                } else {
                    let Some(n) = number(&days).filter(|n| *n <= 36500) else {
                        return self.admin_error("请填写 1 至 36500 天，或留空。");
                    };
                    let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
                        return self.admin_error("请检查系统时间。");
                    };
                    (Some((now.as_secs() + n * 86400) as i64), format!("{n} 天"))
                };
                (
                    Operation::Grant {
                        user: member,
                        cosmetic_id: id(&item),
                        expires_at: expiry,
                    },
                    Some(member),
                    format!(
                        "向成员 #{member} 发放「{}」 · {note}？",
                        text(&item, "name")
                    ),
                )
            }
            "revoke" if ui.get_can_grant() && self.catalog.member.is_some() => {
                let Some(item) = item else { return };
                let member = self.catalog.member.unwrap_or_default();
                (
                    Operation::RevokeGrant { id: id(&item) },
                    Some(member),
                    format!("回收成员 #{member} 的「{}」并卸下？", text(&item, "name")),
                )
            }
            _ => return,
        };
        ui.set_catalog_confirm(review.2.into());
        self.catalog.review = Some((review.0, review.1));
    }
}
