use super::{Controller, ListRow, State, library::size, view::stamp};
use rble_desktop::{Command, Operation, ReleaseChannel};
use serde_json::Value;
use slint::{ComponentHandle, ModelRc, VecModel};

#[derive(Default)]
pub(super) struct Manager {
    pub(super) pending: Option<u32>,
    catalog: Value,
    preview: Option<(ReleaseChannel, u64, String)>,
}

fn channel(ui: &State<'_>) -> ReleaseChannel {
    match ui.get_release_channel() {
        1 => ReleaseChannel::Beta,
        2 => ReleaseChannel::Stable,
        _ => ReleaseChannel::Preview,
    }
}

fn rows<'a>(data: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    data[key].as_array().into_iter().flatten()
}
fn number(v: &Value) -> u64 {
    v.as_u64().unwrap_or_default()
}

impl Manager {
    pub(super) fn clear(&mut self, ui: &State<'_>) {
        *self = Self::default();
        ui.set_release_busy(false);
        ui.set_release_confirm(false);
        ui.set_release_changed(false);
        ui.set_release_packages(ModelRc::default());
        ui.set_release_channel(0);
        ui.set_release_title("".into());
        ui.set_release_info("".into());
        ui.set_release_history("".into());
    }
    pub(super) fn reply(&mut self, ui: &State<'_>, data: Option<Value>) {
        self.pending = None;
        ui.set_release_busy(false);
        if !ui.get_can_release() || ui.get_panel() != 10 {
            return;
        }
        if let Some(v) = data {
            if v["items"].is_array() {
                self.catalog = v;
            } else if v["manifest"]["channel"] == channel(ui).name() {
                if v["changed"] == true
                    && let (Some(rev), Some(digest)) =
                        (v["expected_revision"].as_u64(), v["digest"].as_str())
                {
                    self.preview = Some((channel(ui), rev, digest.to_owned()));
                }
                render(ui, Some(&v));
                return;
            }
        }
        self.select(ui)
    }
    fn select(&mut self, ui: &State<'_>) {
        self.preview = None;
        let track = channel(ui).name();
        let history = rows(&self.catalog, "history")
            .filter(|h| h["channel"] == track)
            .map(|h| {
                format!(
                    "#{}  {}",
                    h["revision"],
                    stamp(h["published_at"].as_i64().unwrap_or(0))
                )
            })
            .collect::<Vec<_>>();
        ui.set_release_history(history.join("\n").into());
        render(
            ui,
            rows(&self.catalog, "items").find(|item| item["manifest"]["channel"] == track),
        );
    }
}

fn render(ui: &State<'_>, item: Option<&Value>) {
    ui.set_release_changed(false);
    let Some(item) = item else {
        ui.set_release_title("本社区还没有通知过这个通道。".into());
        ui.set_release_packages(ModelRc::default());
        ui.set_release_info("".into());
        return;
    };
    let manifest = &item["manifest"];
    let status = if let Some(revision) = item["revision"].as_u64() {
        format!("已通知 · #{revision}")
    } else if item["changed"] == true {
        ui.set_release_changed(true);
        "签名已验证".to_owned()
    } else {
        "已通知当前版本".to_owned()
    };
    let until = stamp(manifest["expires"].as_i64().unwrap_or(0));
    ui.set_release_title(format!("{status}    有效至 {until}").into());
    let packages = rows(manifest, "packages")
        .take(3)
        .map(|p| {
            let policy = &p["policy"];
            let platform = match p["platform"].as_str() {
                Some("windows-x64") => "Windows x64",
                Some("macos-arm64") => "macOS ARM64",
                Some("android-arm64") => "Android ARM64",
                _ => "—",
            };
            let mut label = format!("全量 {}", size(number(&p["full"]["size"])));
            if let Some(delta) = rows(p, "deltas").next() {
                label.push_str(&format!(
                    " · 增量 {}",
                    size(number(&delta["patch"]["size"]))
                ));
            }
            ListRow {
                title: format!(
                    "{platform}   {} ({})",
                    p["version"].as_str().unwrap_or(""),
                    p["build"]
                )
                .into(),
                key: label.into(),
                subtitle: format!(
                    "最低构建 {}    图标库 {}    灰度 {}%    {} 生效",
                    policy["minimum_build"],
                    policy["icon_pack_version"],
                    number(&policy["rollout_bps"]) as f64 / 100.,
                    stamp(policy["starts_at"].as_i64().unwrap_or(0))
                )
                .into(),
                ..Default::default()
            }
        })
        .collect::<Vec<_>>();
    ui.set_release_packages(ModelRc::new(VecModel::from(packages)));
    ui.set_release_info(
        format!(
            "SHA-256  {}\nEd25519  {}\n\n{}",
            item["digest"].as_str().unwrap_or(""),
            item["signature"].as_str().unwrap_or(""),
            serde_json::to_string_pretty(manifest).unwrap_or_default()
        )
        .into(),
    );
}

impl Controller {
    pub fn release_action(&mut self, op: &str) {
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        if !ui.get_can_release() || ui.get_panel() != 10 || ui.get_release_busy() {
            return;
        }
        let track = channel(&ui);
        let action = match op {
            "load" => Operation::Releases,
            "select" => return self.releases.select(&ui),
            "preview" => Operation::PreviewRelease { channel: track },
            "publish" if ui.get_release_confirm() => {
                let Some((channel, expected_revision, digest)) = self.releases.preview.take()
                else {
                    return;
                };
                if channel != track {
                    return;
                }
                Operation::AnnounceRelease {
                    channel,
                    expected_revision,
                    digest,
                }
            }
            _ => return,
        };
        ui.set_release_confirm(false);
        ui.set_release_changed(false);
        self.releases.preview = None;
        ui.set_error(false);
        ui.set_message("".into());
        self.admin_serial = self.admin_serial.wrapping_add(1);
        let request = self.admin_serial;
        if self.desktop.dispatch(Command::Manage {
            request,
            action: Box::new(action),
        }) {
            self.releases.pending = Some(request);
            ui.set_release_busy(true);
        } else {
            ui.set_error(true);
            ui.set_message("操作未送出，请稍后重试。".into());
        }
    }
}
