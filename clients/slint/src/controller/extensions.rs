use super::{Controller, ListRow, State, with_app};
use rble_desktop::{Command, Operation, PluginAction};
use serde_json::{Value, json};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use zeroize::Zeroizing;

#[derive(Default)]
pub(super) struct Manager {
    inventory: Value,
    item: Value,
    pending: Option<u32>,
    proposal: Option<Operation>,
    module: Option<String>,
    ticket: Option<Zeroizing<String>>,
    generation: u64,
}

fn issue(ui: &State<'_>, text: &str) {
    ui.set_error(true);
    ui.set_message(text.into());
}
fn labels(values: &Value) -> slint::SharedString {
    values
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join(", ")
        .into()
}
fn ids(text: &str) -> Option<Vec<u64>> {
    text.split(|c: char| c == ',' || c == '，' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .map(|id| id.parse().ok().filter(|n| *n > 0))
        .collect()
}
fn status(item: &Value) -> String {
    if !item["enabled"].as_bool().unwrap_or(false) {
        "已停用".into()
    } else if item["status"]["tripped"] == true {
        "已熔断".into()
    } else if let Some(exp) = item["expires_at"].as_i64() {
        time::OffsetDateTime::from_unix_timestamp(exp)
            .map(|t| {
                if t <= time::OffsetDateTime::now_utc() {
                    "已过期".into()
                } else {
                    format!("{} 到期", t.date())
                }
            })
            .unwrap_or_default()
    } else {
        "运行中".into()
    }
}

impl Manager {
    pub(super) fn accepts(&self, request: u32) -> bool {
        self.pending == Some(request)
    }
    pub(super) fn clear(&mut self, ui: &State<'_>) {
        *self = Self {
            generation: self.generation.wrapping_add(1),
            ..Default::default()
        };
        ui.set_ext_items(ModelRc::default());
        ui.set_ext_choices(ModelRc::default());
        ui.set_ext_busy(false);
        ui.set_ext_editing(false);
        ui.set_ext_dirty(false);
        ui.set_ext_ticket(false);
        ui.set_ext_name("".into());
        ui.set_ext_id("".into());
        ui.set_ext_hash("".into());
        ui.set_ext_status("".into());
        ui.set_ext_roles("".into());
        ui.set_ext_cosmetics("".into());
        ui.set_ext_settings("".into());
        ui.set_ext_confirm("".into());
    }

    fn inventory(&mut self, ui: &State<'_>, data: Value) {
        self.clear(ui);
        let entries = data["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| ListRow {
                key: item["id"].to_string().into(),
                title: item["name"].as_str().unwrap_or_default().into(),
                subtitle: format!("{} · r{}", status(item), item["revision"]).into(),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        ui.set_ext_items(ModelRc::new(VecModel::from(entries)));
        self.inventory = data;
    }
    fn select(&mut self, ui: &State<'_>, id: &str, account: i64) {
        if !self.inventory["options"].is_object() {
            return issue(ui, "请先刷新列表。");
        }
        let item = if id.is_empty() {
            Value::Null
        } else {
            let Some(item) = self.inventory["items"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|v| v["id"].as_i64() == id.parse().ok())
            else {
                return;
            };
            item.clone()
        };
        self.generation = self.generation.wrapping_add(1);
        self.proposal = None;
        self.module = None;
        let plugin = ui.get_ext_plugins();
        let m = &item["manifest"];
        ui.set_ext_editing(true);
        ui.set_ext_dirty(false);
        ui.set_ext_id(id.into());
        ui.set_ext_confirm("".into());
        ui.set_ext_enabled(item["enabled"] == true);
        ui.set_ext_editable(id.is_empty() || (plugin && item["sponsor"] == account));
        ui.set_ext_name(item["name"].as_str().unwrap_or_default().into());
        ui.set_ext_version(m["version"].as_str().unwrap_or("1.0.0").into());
        ui.set_ext_days("30".into());
        ui.set_ext_roles(labels(&m["roles"]));
        ui.set_ext_cosmetics(labels(&m["cosmetics"]));
        ui.set_ext_settings(if m["config"].is_object() {
            serde_json::to_string_pretty(&m["config"])
                .unwrap_or_default()
                .into()
        } else {
            "{}".into()
        });
        ui.set_ext_hash(m["sha256"].as_str().unwrap_or_default().into());
        let mut info = String::new();
        if !id.is_empty() {
            info = format!("{} · #{} · r{}", status(&item), id, item["revision"]);
            if plugin {
                let s = &item["status"];
                info.push_str(&format!(
                    " · {} 次调用 · {} µs · {} Fuel",
                    s["calls"],
                    s["last_us"].as_u64().unwrap_or(0),
                    s["last_fuel"].as_u64().unwrap_or(0)
                ));
                for e in item["errors"].as_array().into_iter().flatten() {
                    info.push_str(&format!(
                        "\nr{} · {} · {}",
                        e["revision"],
                        e["at"],
                        e["code"].as_str().unwrap_or_default()
                    ));
                }
            }
        }
        ui.set_ext_status(info.into());
        let mut rows = Vec::new();
        for (group, label) in [
            ("channels", "授权频道"),
            ("events", "订阅事件"),
            ("capabilities", "能力"),
            ("hooks", "同步钩子"),
        ] {
            let chosen = if group == "hooks" {
                &m[group]
            } else {
                &item["scope"][group]
            };
            let empty = Vec::new();
            let values = chosen.as_array().unwrap_or(&empty);
            let Some(opts) = self.inventory["options"][group].as_array() else {
                continue;
            };
            if opts.is_empty() && values.is_empty() {
                continue;
            }
            rows.push(ListRow {
                title: label.into(),
                badge: true,
                ..Default::default()
            });
            for choice in opts {
                let Some(key) = choice["key"].as_str() else {
                    continue;
                };
                rows.push(ListRow {
                    key: format!("{group}/{key}").into(),
                    title: choice["label"].as_str().unwrap_or(key).into(),
                    active: values.contains(&choice["key"]),
                    ..Default::default()
                });
            }
            for missing in values
                .iter()
                .filter(|v| !opts.iter().any(|opt| opt["key"] == **v))
                .filter_map(Value::as_str)
            {
                rows.push(ListRow {
                    key: format!("{group}/{missing}").into(),
                    title: format!("已失效 · {missing}").into(),
                    active: true,
                    ..Default::default()
                });
            }
        }
        ui.set_ext_choices(ModelRc::new(VecModel::from(rows)));
        self.item = item;
    }

    fn prepare(&self, ui: &State<'_>, op: &str) -> Result<(Operation, String), &'static str> {
        let id = self.item["id"].as_u64();
        let revision = self.item["revision"].as_u64().unwrap_or(0);
        let plugins = ui.get_ext_plugins();
        if op != "save" {
            let id = id.ok_or("请选择记录。")?;
            if !plugins && op == "remove" {
                return Ok((
                    Operation::RevokeBot { id },
                    "永久撤销机器人并断开连接？".into(),
                ));
            }
            let (action, title) = match op {
                "remove" => (PluginAction::Uninstall, "卸载并清空插件存储？"),
                "enable" => (PluginAction::Enable, "确认启用？"),
                "disable" => (PluginAction::Disable, "确认停用？"),
                "reload" => (PluginAction::Reload, "确认热重载？"),
                _ => return Err("操作不可用。"),
            };
            return Ok((
                Operation::Plugin {
                    id,
                    revision,
                    action,
                },
                title.into(),
            ));
        }
        let name = ui.get_ext_name().trim().to_owned();
        if name.is_empty() {
            return Err("请填写名称。");
        }
        let mut scope = json!({"channels":[],"capabilities":[],"events":[],"hooks":[]});
        for row in ui.get_ext_choices().iter().filter(|r| r.active) {
            let (key, value) = row.key.split_once('/').ok_or("请检查授权。")?;
            scope[key]
                .as_array_mut()
                .ok_or("请检查授权。")?
                .push(json!(value));
        }
        let hooks = scope.as_object_mut().unwrap().remove("hooks").unwrap();
        if !plugins {
            let valid_days = ui
                .get_ext_days()
                .parse::<u16>()
                .ok()
                .filter(|n| (1..=365).contains(n))
                .ok_or("有效期为 1 到 365 天。")?;
            return if let Some(id) = id {
                Ok((
                    Operation::RotateBot {
                        id,
                        revision,
                        valid_days,
                    },
                    "旧令牌立即失效，现有连接会断开。".into(),
                ))
            } else {
                Ok((
                    Operation::CreateBot {
                        body: json!({"name":name,"valid_days":valid_days,"scope":scope}),
                    },
                    "按所选范围生成令牌？".into(),
                ))
            };
        }
        if !ui.get_ext_editable() || ui.get_ext_hash().is_empty() {
            return Err("请先选择 WASM 模块。");
        }
        let config = serde_json::from_str::<Value>(&ui.get_ext_settings())
            .ok()
            .filter(Value::is_object)
            .ok_or("请检查配置 JSON。")?;
        let roles = ids(&ui.get_ext_roles()).ok_or("请检查角色 ID。")?;
        let cosmetics = ids(&ui.get_ext_cosmetics()).ok_or("请检查装扮 ID。")?;
        let mut body = json!({"name":name,"revision":revision,
            "manifest":{"abi":1,"version":ui.get_ext_version().trim(),"scope":scope,"hooks":hooks,
                "roles":roles,"cosmetics":cosmetics,"config":config,"sha256":ui.get_ext_hash().as_str()}});
        if let Some(module) = &self.module {
            body["module"] = json!(module);
        }
        Ok((
            Operation::SavePlugin { id, body },
            "授权并启用所选模块？".into(),
        ))
    }
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn copy_private(value: &str) -> bool {
    #[cfg(target_os = "macos")]
    use arboard::SetExtApple;
    #[cfg(windows)]
    use arboard::SetExtWindows;
    let Ok(mut clipboard) = arboard::Clipboard::new() else {
        return false;
    };
    let paste = clipboard.set().exclude_from_history();
    #[cfg(windows)]
    let paste = paste.exclude_from_monitoring().exclude_from_cloud();
    paste.text(value).is_ok()
}
#[cfg(not(any(target_os = "macos", windows)))]
pub(super) fn copy_private(_: &str) -> bool {
    false
}

impl Controller {
    fn accept_module(&mut self, (hash, bytes): (String, String)) {
        let Some(window) = &self.admin else { return };
        window.global::<State>().set_ext_hash(hash.into());
        window.global::<State>().set_ext_dirty(true);
        self.extensions.module = Some(bytes);
    }

    #[cfg(feature = "preview")]
    pub(crate) fn test_module(&mut self, bytes: &[u8]) {
        self.accept_module(rble_desktop::plugin_file(bytes).expect("WASM test fixture"));
    }

    pub(super) fn extension_reply(&mut self, request: u32, data: Option<Value>) {
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        let panel = &mut self.extensions;
        if !panel.accepts(request) {
            return;
        }
        panel.pending = None;
        ui.set_ext_busy(false);
        let Some(mut data) = data else { return };
        if ui.get_panel() != 9 {
            return;
        }
        if data["items"].is_array() {
            panel.inventory(&ui, data);
        } else if let Value::String(token) = data["token"].take() {
            panel.ticket = Some(Zeroizing::new(token));
            ui.set_ext_ticket(true);
            let generation = panel.generation;
            slint::Timer::single_shot(std::time::Duration::from_secs(60), move || {
                with_app(|c| {
                    if c.extensions.generation == generation && c.extensions.ticket.is_some() {
                        c.extension_action("forget", "");
                    }
                })
            });
        } else {
            self.extension_action("load", "");
        }
    }

    pub(crate) fn extension_action(&mut self, op: &str, key: &str) {
        let Some(window) = self.admin.as_ref().map(ComponentHandle::clone_strong) else {
            return;
        };
        let ui = window.global::<State>();
        if ui.get_panel() != 9 || ui.get_ext_busy() {
            return;
        }
        let panel = &mut self.extensions;
        if !ui.get_can_plugins() && !ui.get_can_bots() {
            return;
        }
        if ui.get_ext_ticket() && !matches!(op, "copy" | "forget") {
            return;
        }
        if !ui.get_ext_confirm().is_empty() && !matches!(op, "cancel" | "confirm") {
            return;
        }
        ui.set_error(false);
        ui.set_message("".into());
        let action = match op {
            "load" | "plugins" | "bots" | "forget" | "copy" => {
                if op == "copy" {
                    if !panel
                        .ticket
                        .as_ref()
                        .is_some_and(|value| copy_private(value))
                    {
                        return issue(&ui, "复制失败，请检查剪贴板权限。");
                    }
                    ui.set_message("已复制，请保存在安全位置。".into());
                }
                let plugins = match op {
                    "plugins" => true,
                    "bots" => false,
                    _ => ui.get_ext_plugins(),
                };
                if !(if plugins {
                    ui.get_can_plugins()
                } else {
                    ui.get_can_bots()
                }) {
                    return;
                }
                panel.clear(&ui);
                ui.set_ext_plugins(plugins);
                Operation::Extensions { plugins }
            }
            "new" | "edit" => return panel.select(&ui, key, self.account_id),
            "toggle" if ui.get_ext_editable() => {
                let list = ui.get_ext_choices();
                if let Some((i, mut row)) = list
                    .iter()
                    .enumerate()
                    .find(|(_, r)| !r.badge && r.key == key)
                {
                    row.active = !row.active;
                    ui.set_ext_dirty(true);
                    list.set_row_data(i, row);
                }
                return;
            }
            "cancel" => {
                panel.proposal = None;
                ui.set_ext_confirm("".into());
                return;
            }
            "confirm" => {
                ui.set_ext_confirm("".into());
                let Some(op) = panel.proposal.take() else {
                    return;
                };
                op
            }
            "choose" if ui.get_ext_plugins() && ui.get_ext_editable() => {
                #[cfg(any(target_os = "macos", windows))]
                {
                    let generation = panel.generation;
                    ui.set_ext_busy(true);
                    // Defer the native picker until the controller is no longer borrowed.
                    let _ = slint::invoke_from_event_loop(move || {
                        let path = rfd::FileDialog::new()
                            .add_filter("WebAssembly", &["wasm"])
                            .pick_file();
                        std::thread::spawn(move || {
                            use std::io::Read;
                            let selection = path.map(|path| {
                                let mut bytes = Vec::new();
                                let file = std::fs::File::open(path).ok()?;
                                if !file.metadata().ok()?.is_file() {
                                    return None;
                                }
                                file.take(1048577).read_to_end(&mut bytes).ok()?;
                                rble_desktop::plugin_file(&bytes).ok()
                            });
                            let _ = slint::invoke_from_event_loop(move || {
                                with_app(|c| {
                                    if c.extensions.generation != generation {
                                        return;
                                    }
                                    let Some(window) =
                                        c.admin.as_ref().map(ComponentHandle::clone_strong)
                                    else {
                                        return;
                                    };
                                    let state = window.global::<State>();
                                    state.set_ext_busy(false);
                                    match selection {
                                        Some(Some(module)) => c.accept_module(module),
                                        Some(None) => {
                                            issue(&state, "请选择不超过 1 MiB 的 WASM 模块。")
                                        }
                                        None => (),
                                    }
                                })
                            });
                        });
                    });
                }
                return;
            }
            _ if ui.get_ext_editing() => {
                match panel.prepare(&ui, op) {
                    Ok((command, label)) => {
                        panel.proposal = Some(command);
                        ui.set_ext_confirm(label.into());
                    }
                    Err(reason) => issue(&ui, reason),
                }
                return;
            }
            _ => return,
        };
        self.admin_serial = self.admin_serial.wrapping_add(1);
        let request = self.admin_serial;
        if self.desktop.dispatch(Command::Manage {
            request,
            action: Box::new(action),
        }) {
            panel.pending = Some(request);
            ui.set_ext_busy(true);
        } else {
            issue(&ui, "操作未送出，请稍后重试。");
        }
    }
}
