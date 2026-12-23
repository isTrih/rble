//! One lazily-created native window. Chat selection, drafts, voice and the
//! management request queue have distinct lifetimes.
use super::{Controller, extensions, with_app};
use crate::{AdminSection, AdminWindow, Console, ListRow, PermissionRow, State, media, view};
use rble_desktop::{AccountAction, AdminList, Command, ConnectionRecord, Operation};
use serde_json::{Value, json};
use slint::{ComponentHandle, ModelRc, Timer, VecModel, winit_030::WinitWindowAccessor};
use std::time::Duration;
use zeroize::Zeroizing;

mod access;
mod call;
pub(super) use call::CallMenu;
pub(crate) use call::bind as bind_calls;
mod members;
mod operations;
#[cfg(feature = "preview")]
mod preview;
mod render;
mod requests;
#[cfg(feature = "preview")]
pub(crate) use preview::preview;
use render::{invite_status, render_quota, render_status, role_name};

const USERS: i32 = 12;
const ROLES: i32 = 13;
const RULES: i32 = 14;
const INVITES: i32 = 15;
const MEDIA: i32 = 16;
const AUDIT: i32 = 17;
const STATUS: i32 = 18;
const HOME: i32 = 20;
const SECTIONS: &[(i32, &str, u64)] = &[
    (USERS, "成员管理", 1 << 1 | 1 << 2 | 1 << 4 | 1 << 6),
    (ROLES, "角色与权限", 1 << 4),
    (RULES, "权限覆写", 1 << 4),
    (INVITES, "邀请码", 1 << 3),
    (6, "频道与论坛", 1 << 19),
    (11, "装扮管理", 1 << 5 | 1 << 6),
    (MEDIA, "媒体存储", 1 << 21),
    (8, "客户端云控", 1 << 14),
    (10, "版本分发", 1 << 15),
    (9, "插件与机器人", 1 << 16 | 1 << 17),
    (STATUS, "运行状态", 1 << 22),
    (AUDIT, "操作审计", 1 << 7),
];

#[derive(Default, PartialEq, Eq)]
struct Access {
    account: i64,
    mask: u64,
    roles: Vec<i64>,
}

fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(rows))
}

#[derive(Default)]
pub(super) struct Manager {
    access: Access,
    page: Page,
    proposal: Option<Proposal>,
    pending: Option<(u32, Job)>,
    secret: Option<Zeroizing<String>>,
}

#[derive(Default)]
struct Page {
    items: Vec<Value>,
    selected: Option<Value>,
    roles: Vec<Value>,
    batch: members::Batch,
    allow: u64,
    deny: u64,
    query: String,
    history: Vec<ConnectionRecord>,
}

enum Job {
    List(bool),
    Roles,
    Batch,
    Save,
}
enum Proposal {
    Change(Operation),
    Navigate(i32),
    Select(String),
    Channel(String),
    Extension(String, String),
}

fn bind(window: &AdminWindow) {
    crate::presentation::secondary_surface(window.window());
    let ui = window.global::<State>();
    ui.set_apple(cfg!(target_os = "macos"));
    ui.on_thumbnail(crate::media::thumbnail::sample);
    ui.on_pieces(view::pieces);
    ui.on_title_paint(|hex| view::title_paint(&hex));
    super::catalog::bind_editor(&ui);
    ui.on_skin(media::ornaments::get);
    ui.on_load_skin(media::ornaments::request);
    ui.on_picture(media::picture);
    ui.on_fetch(media::fetch);
    ui.on_choose(|kind| {
        if matches!(kind.as_str(), "cosmetic" | "channel-icon") {
            media::choose(kind)
        }
    });
    ui.on_open(|page| with_app(|c| c.open_admin(page)));
    ui.on_extension(|op, id| with_app(|c| c.try_extension(&op, &id)));
    ui.on_catalog_action(|op, value| with_app(|c| c.catalog_action(&op, &value)));
    ui.on_release_action(|op| with_app(|c| c.release_action(&op)));
    ui.on_config_action(|op| with_app(|c| c.config_action(&op)));
    ui.on_manage(|op, id| with_app(|c| c.try_manage(&op, &id)));
    window
        .global::<Console>()
        .on_act(|op, item| with_app(|c| c.console_action(&op, &item)));
    let weak = window.as_weak();
    window.window().on_close_requested(move || {
        let old = weak.clone();
        Timer::single_shot(Duration::ZERO, move || {
            if old.upgrade().is_some() {
                with_app(|c| c.try_navigate(0));
            }
        });
        slint::CloseRequestResponse::KeepWindowShown
    });
}

impl Controller {
    pub(super) fn admin_access(&mut self, account: i64, mask: u64, roles: Vec<i64>) {
        let access = Access {
            account,
            mask,
            roles,
        };
        if access != self.manager.access {
            self.close_admin();
            self.manager.access = access;
        }
        self.window
            .global::<State>()
            .set_can_admin(self.manager.access.sections().next().is_some());
        self.sync_admin_media();
    }

    pub(crate) fn sync_admin_media(&self) {
        let Some(window) = &self.admin else { return };
        let src = self.window.global::<State>();
        let dst = window.global::<State>();
        dst.set_host(src.get_host());
        dst.set_nickname(src.get_nickname());
        dst.set_cover(src.get_cover());
        dst.set_media_ready(src.get_media_ready());
        dst.set_avatar_busy(src.get_avatar_busy());
        dst.set_uploading(src.get_uploading());
        dst.set_painting(self.visible);
        dst.set_theme_animations(src.get_theme_animations());
        dst.set_game(src.get_playing());
        dst.set_accent(src.get_accent());
        dst.set_tint(src.get_tint());
        dst.set_theme_font(src.get_theme_font());
    }

    pub(super) fn admin_error(&self, message: &str) {
        if let Some(window) = &self.admin {
            issue(&window.global::<State>(), message);
        }
    }

    fn clear_page(&mut self) {
        let Some(window) = self.admin.as_ref().map(ComponentHandle::clone_strong) else {
            return;
        };
        let ui = window.global::<State>();
        let form = window.global::<Console>();
        self.clear_admin();
        self.clear_catalog();
        self.cloud.clear(&ui);
        self.extensions.clear(&ui);
        self.releases.clear(&ui);
        self.admin_serial = self.admin_serial.wrapping_add(1);
        self.manager.clear(&ui, &form);
        ui.set_error(false);
        ui.set_message("".into());
        ui.set_panel(0);
    }

    pub(crate) fn close_admin(&mut self) {
        if self.admin.is_none() {
            return;
        }
        self.clear_page();
        if let Some(window) = self.admin.take() {
            window.global::<State>().set_painting(false);
            let _ = window.hide();
        }
        self.window.global::<State>().set_admin_open(false);
    }

    // Clean views and one-time credentials can be dropped on minimize.
    // Keep unsaved forms in memory, but release the native drawing surface.
    pub(super) fn suspend_admin(&mut self) {
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        let form = window.global::<Console>();
        if ui.get_ext_ticket()
            || !form.get_secret().is_empty()
            || !(self.admin_dirty(&ui, &form) || busy(&ui, &form))
        {
            return self.close_admin();
        }
        if ui.get_reveal() {
            ui.set_reveal(false);
            view::history(&ui, &self.manager.page.history);
        }
        ui.set_painting(false);
        let _ = window.hide();
    }

    pub(super) fn resume_admin(&self) {
        let Some(window) = &self.admin else { return };
        if !window.window().is_visible() {
            self.sync_admin_media();
            if window.show().is_err() {
                self.update_error("管理中心未能恢复，请再次打开。");
            }
        }
    }

    pub(super) fn open_admin(&mut self, page: i32) {
        if !self.visible || self.account_id == 0 || self.manager.access.account != self.account_id {
            return;
        }
        let Some((first, _)) = self.manager.access.sections().next() else {
            return;
        };
        if page != HOME && !self.manager.access.can_open(page) {
            return;
        }
        let opening = self.admin.is_none();
        if opening {
            let Ok(window) = AdminWindow::new() else {
                return self.update_error("无法打开管理中心。");
            };
            bind(&window);
            self.manager.access.configure(&window);
            self.admin = Some(window);
            self.sync_admin_media();
        }
        let Some(window) = &self.admin else { return };
        window.window().set_minimized(false);
        if !window.window().is_visible() && window.show().is_err() {
            self.close_admin();
            return self.update_error("无法显示管理中心。");
        }
        window.window().with_winit_window(|w| w.focus_window());
        self.window.global::<State>().set_admin_open(true);
        if opening {
            self.navigate(if page == HOME { first } else { page });
        } else if page != HOME && page != window.global::<State>().get_panel() {
            self.try_navigate(page);
        }
    }

    fn profile_dirty(&self, ui: &State<'_>) -> bool {
        self.channel.as_ref().is_some_and(|c| {
            let p = &c.profile;
            p.nickname != ui.get_channel_nick().as_str()
                || p.avatar != ui.get_channel_avatar().as_str()
                || ui.get_channel_icon_busy()
                || c.icon_upload_id != ui.get_channel_icon().parse::<i64>().ok()
                || p.announcement != ui.get_channel_notice().as_str()
                || p.description != ui.get_channel_description().as_str()
                || (p.mode == rble_desktop::chat::Mode::VoiceOnly) != ui.get_channel_voice_only()
        })
    }

    fn admin_dirty(&self, ui: &State<'_>, form: &Console<'_>) -> bool {
        match ui.get_panel() {
            6 => {
                !ui.get_new_section().is_empty()
                    || !ui.get_new_channel().is_empty()
                    || self.profile_dirty(ui)
            }
            8 => ui.get_config_dirty(),
            9 => ui.get_ext_editing() && (ui.get_ext_dirty() || ui.get_ext_id().is_empty()),
            11 => ui.get_catalog_edit(),
            _ => form.get_dirty(),
        }
    }

    fn try_manage(&mut self, op: &str, key: &str) {
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        let form = window.global::<Console>();
        if self.manager.proposal.is_some() {
            return;
        }
        if op == "edit" {
            if key == ui.get_managed().as_str() && self.channel.is_some() {
                return;
            }
            if self.profile_dirty(&ui) {
                return self.manager.discard(&form, Proposal::Channel(key.into()));
            }
        }
        self.manage(op, key);
    }

    fn try_extension(&mut self, op: &str, key: &str) {
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        let form = window.global::<Console>();
        if self.manager.proposal.is_some() || ui.get_panel() != 9 {
            return;
        }
        if matches!(op, "new" | "edit" | "plugins" | "bots") && self.admin_dirty(&ui, &form) {
            return self
                .manager
                .discard(&form, Proposal::Extension(op.into(), key.into()));
        }
        if ui.get_ext_dirty() && matches!(op, "remove" | "reload" | "enable" | "disable") {
            return issue(&ui, "请先保存修改，或刷新以放弃修改。");
        }
        self.extension_action(op, key);
    }

    fn try_navigate(&mut self, page: i32) {
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        let form = window.global::<Console>();
        if page != 0 && !self.manager.access.can_open(page) {
            return;
        }
        if ui.get_ext_ticket() || !form.get_secret().is_empty() {
            if page == 0 {
                self.close_admin();
            }
            return;
        }
        if busy(&ui, &form) {
            if page == 0 {
                self.manager.ask(
                    &form,
                    Proposal::Navigate(page),
                    "关闭管理中心？",
                    "已提交的操作可能继续执行。离开后请刷新确认结果。",
                    true,
                );
            } else {
                issue(&ui, "请等待当前操作完成。");
            }
            return;
        }
        if !form.get_prompt().is_empty() {
            return;
        }
        if !ui.get_archive().is_empty()
            || !ui.get_config_confirm().is_empty()
            || !ui.get_catalog_confirm().is_empty()
            || !ui.get_ext_confirm().is_empty()
            || ui.get_release_confirm()
        {
            return;
        }
        if self.admin_dirty(&ui, &form) {
            self.manager.discard(&form, Proposal::Navigate(page));
        } else {
            self.navigate(page);
        }
    }

    fn navigate(&mut self, page: i32) {
        if page == 0 {
            return self.close_admin();
        }
        if !self.manager.access.can_open(page) {
            return;
        }
        self.clear_page();
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        let form = window.global::<Console>();
        ui.set_panel(page);
        form.set_heading(section_title(page).into());
        match page {
            6 => self.dispatch(Command::AdminDirectory),
            8 => self.config_action("load"),
            9 => {
                ui.set_ext_plugins(ui.get_can_plugins());
                self.extension_action("load", "");
            }
            10 => self.release_action("load"),
            11 => self.catalog_action("load", ""),
            _ => self.load_console(false),
        }
    }

    pub(super) fn admin_reply(&mut self, request: u32, data: Option<Value>) {
        if self.call_pending(request) {
            self.call_reply(request, data);
            return;
        }
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        let missing = data.is_none();
        if self.catalog.pending == Some(request) {
            self.catalog_reply(data);
        } else if self.releases.pending == Some(request) {
            self.releases.reply(&ui, data);
        } else if self.extensions.accepts(request) {
            self.extension_reply(request, data);
        } else if self.cloud.pending == Some(request) {
            self.cloud.reply(&ui, request, data);
        } else if self
            .manager
            .pending
            .as_ref()
            .is_some_and(|(key, _)| *key == request)
        {
            self.console_reply(request, data);
        } else {
            return;
        }
        if missing {
            self.admin_error("请求未完成，请检查操作权限或刷新后重试。");
        }
    }
}

fn busy(ui: &State<'_>, form: &Console<'_>) -> bool {
    ui.get_config_busy()
        || ui.get_release_busy()
        || ui.get_catalog_busy()
        || ui.get_ext_busy()
        || form.get_busy()
        || ui.get_catalog_uploading()
}

fn issue(ui: &State<'_>, message: &str) {
    ui.set_error(true);
    ui.set_message(message.into());
}
fn section_title(id: i32) -> &'static str {
    SECTIONS
        .iter()
        .find(|(key, _, _)| *key == id)
        .map_or("", |v| v.1)
}

impl Manager {
    fn discard(&mut self, form: &Console<'_>, proposal: Proposal) {
        self.ask(
            form,
            proposal,
            "放弃尚未保存的修改？",
            "继续后将清除当前编辑内容。",
            true,
        );
    }
    fn ask(
        &mut self,
        form: &Console<'_>,
        proposal: Proposal,
        title: &str,
        note: &str,
        danger: bool,
    ) {
        self.proposal = Some(proposal);
        form.set_prompt(title.into());
        form.set_note(note.into());
        form.set_danger(danger);
    }
    fn dismiss(&mut self, form: &Console<'_>) {
        self.proposal = None;
        self.secret = None;
        form.set_secret("".into());
        form.set_prompt("".into());
        form.set_note("".into());
        form.set_danger(false);
    }
    fn clear(&mut self, ui: &State<'_>, form: &Console<'_>) {
        self.dismiss(form);
        self.page = Default::default();
        self.pending = None;
        self.page.batch.members(form);
        form.set_summary("".into());
        form.set_query("".into());
        form.set_rows(ModelRc::default());
        form.set_more(false);
        form.set_busy(false);
        self.clear_details(ui, form);
    }
    fn clear_details(&mut self, ui: &State<'_>, form: &Console<'_>) {
        self.page.selected = None;
        form.set_batch(false);
        self.page.allow = 0;
        self.page.deny = 0;
        self.page.history.clear();
        form.set_selected("".into());
        form.set_title("".into());
        form.set_subtitle("".into());
        form.set_label("".into());
        form.set_level("".into());
        form.set_xp("".into());
        form.set_metadata("".into());
        form.set_details(ModelRc::default());
        form.set_assignments(ModelRc::default());
        form.set_permissions(ModelRc::default());
        form.set_showing_roles(false);
        form.set_showing_history(false);
        form.set_creating(false);
        form.set_editable(false);
        form.set_is_me(false);
        form.set_disabled(false);
        form.set_dirty(false);
        form.set_scope(0);
        form.set_subject(0);
        form.set_target("".into());
        form.set_resource("".into());
        ui.set_history(ModelRc::default());
        ui.set_reveal(false);
        ui.set_more_history(false);
    }
}

const BITS: [&str; 24] = [
    "连接语音",
    "查看成员",
    "管理账号",
    "管理邀请",
    "管理角色",
    "管理装扮库",
    "发放与回收装扮",
    "查看审计",
    "查看频道",
    "发送消息",
    "创建话题",
    "上传媒体",
    "提及全员",
    "管理消息",
    "发布配置",
    "发布版本",
    "管理插件",
    "管理机器人",
    "查看成员 IP",
    "管理频道",
    "公共置顶",
    "管理媒体",
    "查看运行状态",
    "上传频道文件",
];
const SCOPED: [u32; 9] = [0, 8, 9, 10, 11, 12, 13, 20, 23];
const SCOPES: [&str; 4] = ["channel", "server", "group", "resource"];
const SUBJECTS: [&str; 2] = ["role", "user"];

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn number(v: &Value, k: &str) -> u64 {
    v[k].as_u64()
        .or_else(|| text(v, k).parse().ok())
        .unwrap_or(0)
}
fn id(v: &Value) -> u64 {
    number(v, "id")
}
fn rows<'a>(v: &'a Value, k: &str) -> impl Iterator<Item = &'a Value> {
    v[k].as_array().into_iter().flatten()
}
fn stamp(v: &Value, k: &str) -> String {
    v[k].as_i64().map(view::stamp).unwrap_or_else(|| "—".into())
}

fn positive(s: &str) -> Option<u64> {
    s.trim()
        .parse::<u64>()
        .ok()
        .filter(|n| (1..=9_007_199_254_740_991).contains(n))
}
