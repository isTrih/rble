//! Permission-scoped catalog. File contents stay on the upload worker.
//! Confirmations keep the exact reviewed target and operation.
use super::{Controller, State};
use crate::{ListRow, WardrobeRow};
use rble_desktop::{AdminList, Command, ImportedCosmetic, MediaAction, Operation};
use serde_json::{Value, json};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::path::PathBuf;

mod edit;
mod groups;
mod studio;

#[cfg(feature = "preview")]
pub(crate) fn tune_preview(ui: &State, op: &str, value: &str) {
    if let Some(field) = op.strip_prefix("tune:") {
        edit::tune(ui, field, value).unwrap()
    }
}

pub(super) fn bind_editor(ui: &State) {
    ui.on_patches(crate::media::ornaments::patches);
    ui.on_catalog_design(studio::design);
}

const KINDS: [(&str, &str); 7] = [
    ("badge", "徽章"),
    ("title", "头衔"),
    ("avatar", "头像"),
    ("avatar_frame", "头像框"),
    ("chat_bubble", "聊天气泡"),
    ("profile_background", "资料卡边框"),
    ("ui_background", "界面背景"),
];

#[derive(Default)]
pub(super) struct Catalog {
    pub(super) pending: Option<u32>,
    pub(super) upload: Option<String>,
    entries: Vec<Value>,
    member: Option<u64>,
    groups: Option<groups::Groups>,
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
        ui.set_catalog_group_name("".into());
        ui.set_catalog_groups(ModelRc::default());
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
        ui.set_catalog_background("".into());
        ui.set_catalog_title_mode(0);
        ui.set_catalog_summary("".into());
        ui.set_catalog_originals(ModelRc::default());
        ui.set_catalog_local(ModelRc::default());
        ui.set_catalog_slot(0);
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
        ui.set_catalog_originals(studio::keys(&item["asset"], &item["style"]));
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
        ui.set_catalog_background(text(style, "background_color").into());
        ui.set_catalog_color(
            style["text_color"]
                .as_str()
                .or(style["color"].as_str())
                .unwrap_or_default()
                .into(),
        );
        if item["asset"].is_object() {
            ui.set_catalog_title_mode(if style["text"].is_string() { 2 } else { 1 });
            Self::picture(ui, &item["asset"]);
        }
        ui.set_catalog_edit(true);
    }
    fn operation(&self, ui: &State<'_>) -> edit::Checked<Operation> {
        let kind = KINDS
            .get(ui.get_catalog_kind() as usize)
            .ok_or("请选择装扮类型")?
            .0;
        let asset = if kind == "title" && !ui.get_catalog_illustrated() {
            Value::Null
        } else {
            json_object(&ui.get_catalog_asset()).ok_or("请先选择图片或修正素材 JSON")?
        };
        let mut style = json_object(&ui.get_catalog_style()).ok_or("请先修正样式 JSON")?;
        if kind == "title" && ui.get_catalog_title_mode() == 1 {
            edit::image_only(&mut style);
        } else if kind == "title" {
            let label = ui.get_catalog_title();
            if label.trim().is_empty() || label.trim().chars().count() > 64 {
                return Err("头衔文字需要 1 至 64 个字符");
            }
            let color = ui.get_catalog_color();
            let bg = ui.get_catalog_background();
            if [color.trim(), bg.trim()]
                .iter()
                .any(|v| !v.is_empty() && !studio::hex(v))
            {
                return Err("文字和背景颜色请使用 #RRGGBB 或 #RRGGBBAA");
            }
            edit::title(&mut style, &label, &color, &bg);
        }
        studio::validate(&asset, &style, ui.get_catalog_kind())?;
        let name = ui.get_catalog_name();
        if !(1..=64).contains(&name.trim().chars().count()) {
            return Err("名称需要 1 至 64 个字符");
        }
        let sort = ui
            .get_catalog_order()
            .trim()
            .parse::<i32>()
            .map_err(|_| "排序需要填写整数")?;
        let body = json!({"kind":kind,"name":name.trim(),"description":ui.get_catalog_detail().trim(),
            "sort_order":sort,"active":ui.get_catalog_active(),"asset":asset,"style":style});
        Ok(Operation::Cosmetic {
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
                        badge: v["role_bound"] == true,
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
        if let Some(groups) = self.catalog.groups.as_mut() {
            if target.is_some() {
                let count = data["affected"].as_u64();
                ui.set_message(
                    count
                        .map(|n| format!("已更新 {n} 位成员的装扮。"))
                        .unwrap_or_else(|| "已解除用户组绑定。".into())
                        .into(),
                );
                groups.open(&ui);
                self.dispatch_catalog(Operation::RoleGrants);
            } else {
                groups.render(&ui, &data);
            }
            return;
        }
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
    pub(super) fn catalog_uploaded(&mut self, request: String, art: Option<Box<ImportedCosmetic>>) {
        let Some(art) = art else {
            self.catalog.upload = None;
            if let Some(window) = &self.admin {
                window.global::<State>().set_catalog_uploading(false);
                self.admin_error("素材处理失败，请检查图片后重试。");
            }
            return;
        };
        // Even a full render queue must not lose a confirmed upload.
        let asset = art.asset.clone();
        if art.preview.is_none() || !crate::media::ornaments::preview(request.clone(), art) {
            self.catalog_preview(&request, asset, None);
        }
    }

    pub(crate) fn catalog_preview(
        &mut self,
        request: &str,
        asset: Value,
        layer: Option<crate::ArtworkLayer>,
    ) {
        if self.catalog.upload.as_deref() != Some(request) {
            return;
        }
        self.catalog.upload = None;
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        ui.set_catalog_uploading(false);
        if !ui.get_catalog_edit() || !ui.get_can_catalog() || ui.get_panel() != 11 {
            return;
        }
        let index = ui.get_catalog_slot();
        let Some(mut style) = json_object(&ui.get_catalog_style()) else {
            return self.admin_error("请先修正样式 JSON");
        };
        let base = if index == 0 {
            if matches!(ui.get_catalog_kind(), 4 | 5) {
                studio::fit_guides(&asset, &mut style, ui.get_catalog_kind() == 5);
                ui.set_catalog_style(pretty(&style));
            }
            Catalog::picture(&ui, &asset);
            asset.clone()
        } else {
            if let Err(reason) = edit::insert(&mut style, index, asset.clone()) {
                return self.admin_error(reason);
            }
            ui.set_catalog_style(pretty(&style));
            json_object(&ui.get_catalog_asset()).unwrap_or_default()
        };
        if let Some(layer) = layer {
            studio::remember(&ui, &base, &style, &asset, layer);
        } else {
            ui.set_error(false);
            ui.set_message("素材已上传，暂时无法预览。可直接保存，无需重新上传。".into());
        }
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
        if let Some(groups) = self.catalog.groups.as_mut() {
            if !ui.get_can_grant() {
                return;
            }
            match action {
                "back" | "load" => {
                    self.catalog.groups = None;
                    ui.set_catalog_group_name("".into());
                    ui.set_catalog_groups(ModelRc::default());
                    ui.set_catalog_days("".into());
                }
                "refresh" => {
                    groups.open(&ui);
                    self.dispatch_catalog(Operation::RoleGrants);
                }
                "bind" | "individual" | "unbind" => {
                    match groups.review(action, value, &ui.get_catalog_days()) {
                        Ok((operation, note)) => {
                            ui.set_catalog_confirm(note.into());
                            self.catalog.review = Some((operation, None));
                        }
                        Err(reason) => self.admin_error(reason),
                    }
                }
                _ => {}
            }
            return;
        }
        if let Some(field) = action.strip_prefix("tune:") {
            if ui.get_catalog_edit()
                && ui.get_can_catalog()
                && let Err(reason) = edit::tune(&ui, field, value)
            {
                self.admin_error(reason);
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
                    ui.set_catalog_slot(0);
                    let mut options = style(kind);
                    if *kind == "chat_bubble"
                        && let Some(asset) = json_object(&ui.get_catalog_asset())
                    {
                        studio::fit_guides(&asset, &mut options, false);
                    }
                    ui.set_catalog_style(pretty(&options));
                    ui.set_catalog_title("".into());
                    ui.set_catalog_color("#394CC2".into());
                    ui.set_catalog_background("".into());
                    ui.set_catalog_title_mode(i32::from(!ui.get_catalog_asset().is_empty()));
                }
                return;
            }
            "back" => return self.catalog.close_editor(&ui),
            "save" if ui.get_can_catalog() && ui.get_catalog_edit() => {
                let operation = match self.catalog.operation(&ui) {
                    Ok(op) => op,
                    Err(reason) => return self.admin_error(reason),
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
            "groups" if ui.get_can_grant() && self.catalog.member.is_none() => {
                let Some(item) = item else { return };
                let mut groups = groups::Groups::new(&item);
                ui.set_catalog_days("".into());
                groups.open(&ui);
                self.catalog.groups = Some(groups);
                return self.dispatch_catalog(Operation::RoleGrants);
            }
            "grant" if ui.get_can_grant() && self.catalog.member.is_none() => {
                let Some(member) = number(&ui.get_catalog_target()) else {
                    return self.admin_error("请填写成员 ID。");
                };
                let Some(item) = item.filter(|it| it["active"] == true) else {
                    return;
                };
                let (expiry, note) = match groups::expiry(&ui.get_catalog_days()) {
                    Ok(v) => v,
                    Err(reason) => return self.admin_error(reason),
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
                let Some(item) = item.filter(|v| v["role_bound"] != true) else {
                    return;
                };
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
