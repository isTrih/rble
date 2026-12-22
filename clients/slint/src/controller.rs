use crate::{
    ListRow, LoginWindow, MainWindow, State, VoiceWindow, messages, platform, tray::RbleTray, view,
};
use rble_desktop::{
    ChatAction, ChatRequest, Command, ConnectionRecord, Desktop, Grant, Options, Room, Update, chat,
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::cell::RefCell;

fn apply_appearance(ui: &State<'_>, theme: rble_desktop::Appearance) {
    use rble_desktop::config::{Font, Shortcut};
    let color = |rgb: u32| slint::Color::from_argb_encoded(0xff00_0000 | rgb);
    ui.set_accent(color(theme.accent.unwrap_or(0x5063d6)));
    ui.set_tint(color(theme.tint.unwrap_or(0xeaefff)));
    ui.set_welcome(theme.welcome.into());
    ui.set_member_quality(theme.member_quality);
    ui.set_theme_animations(theme.animations);
    ui.set_community_font(
        match theme.font {
            Some(Font::Mono) if cfg!(windows) => "Consolas",
            Some(Font::Mono) => "Menlo",
            Some(Font::Rounded) if cfg!(windows) => "Segoe UI",
            Some(Font::Rounded) => "SF Pro Rounded",
            _ => "",
        }
        .into(),
    );
    if ui.get_font_key() == "server" {
        ui.set_theme_font(ui.get_community_font());
    }
    let shortcuts = theme
        .shortcuts
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| match v {
            Shortcut::Files => Some(7),
            Shortcut::Profile => Some(1),
            Shortcut::Sound => Some(5),
            // The management center already has a permanent entry when authorized.
            Shortcut::Administration => None,
        })
        .collect::<Vec<i32>>();
    ui.set_shortcuts(ModelRc::new(VecModel::from(shortcuts)));
}

thread_local! {
    static APP:RefCell<Option<Controller>>=const{RefCell::new(None)};
}
pub fn with_app(f: impl FnOnce(&mut Controller)) {
    APP.with_borrow_mut(|app| {
        if let Some(app) = app {
            f(app)
        }
    })
}
pub fn shutdown() {
    APP.with_borrow_mut(|app| {
        app.take();
    });
}

pub(crate) mod artwork;
mod catalog;
#[cfg(feature = "preview")]
pub(crate) use catalog::tune_preview;
mod cloud;
mod community;
mod delivery;
mod editor;
mod extensions;
pub mod library;
pub(crate) mod management;
mod overlay;
mod releases;
#[cfg(feature = "tray-test")]
pub mod tray_test;
pub struct Controller {
    pub(crate) admin: Option<crate::AdminWindow>,
    manager: management::Manager,
    artwork: artwork::Artwork,
    catalog: catalog::Catalog,
    cloud: cloud::Editor,
    extensions: extensions::Manager,
    releases: releases::Manager,
    call_menu: Option<management::CallMenu>,
    pending_mute: Option<u32>,
    admin_serial: u32,
    inbox: community::Inbox,
    editor: editor::Editor,
    card_request: u32,
    delivery: delivery::Delivery,
    library: library::Library,
    joined_at: Option<(u32, String)>,
    desktop: Desktop,
    checks: crate::checks::Panel,
    window: MainWindow,
    main_view: std::rc::Rc<crate::presentation::Presentation>,
    login_view: std::rc::Rc<crate::presentation::Presentation>,
    login: LoginWindow,
    overlay: VoiceWindow,
    preview_target: RefCell<Option<chat::Destination>>,
    shortcut: platform::Shortcut,
    global_down: bool,
    local_down: bool,
    snapshot: Option<Box<chat::Snapshot>>,
    reply: Option<i64>,
    files: crate::media::Files,
    pending: Option<String>,
    directory: Option<Box<chat::Directory>>,
    channel: Option<Box<chat::Channel>>,
    icon_upload: Option<(String, String)>,
    tray: RbleTray,
    account_id: i64,
    audio: Options,
    history_target: Option<i64>,
    history: Vec<ConnectionRecord>,
    inventory: Vec<Grant>,
    equipped: Vec<i64>,
    fitting: Option<Vec<i64>>,
    active: Vec<u32>,
    room: Option<Box<Room>>,
    pub visible: bool,
}
impl Controller {
    pub fn install(
        desktop: Desktop,
        login: &LoginWindow,
        window: &MainWindow,
        tray: &RbleTray,
        overlay: &VoiceWindow,
    ) {
        window.global::<State>().set_emojis(messages::emoji_list());
        let mut app = Self {
            admin: None,
            manager: Default::default(),
            desktop,
            checks: Default::default(),
            window: window.clone_strong(),
            main_view: crate::presentation::Presentation::attach(window.window(), true),
            login_view: crate::presentation::Presentation::attach(login.window(), false),
            login: login.clone_strong(),
            overlay: overlay.clone_strong(),
            preview_target: RefCell::default(),
            global_down: false,
            local_down: false,
            shortcut: Default::default(),
            artwork: Default::default(),
            catalog: Default::default(),
            cloud: Default::default(),
            extensions: Default::default(),
            releases: Default::default(),
            call_menu: None,
            pending_mute: None,
            admin_serial: 0,
            inbox: Default::default(),
            editor: Default::default(),
            card_request: 0,
            delivery: Default::default(),
            library: Default::default(),
            joined_at: None,
            snapshot: None,
            reply: None,
            files: Default::default(),
            pending: None,
            directory: None,
            channel: None,
            icon_upload: None,
            tray: tray.clone_strong(),
            account_id: 0,
            audio: Options::listen_only(),
            history_target: None,
            history: vec![],
            inventory: vec![],
            equipped: vec![],
            fitting: None,
            active: vec![],
            room: None,
            visible: false,
        };
        app.init_delivery();
        app.dispatch(Command::Debug {
            action: rble_desktop::DebugAction::Status,
        });
        APP.with_borrow_mut(|slot| *slot = Some(app));
    }
    pub fn dispatch(&self, command: Command) {
        if !self.desktop.dispatch(command) {
            let ui = self.active_ui();
            ui.set_error(true);
            ui.set_message("客户端暂时不可用，请重试。".into());
        }
    }
    pub fn show(&mut self) {
        self.desktop.lifecycle(rble_desktop::Lifecycle::Shown);
        if self.account_id == 0 {
            let _ = self.login_view.show(self.login.window());
            return;
        }
        if self.visible {
            let _ = self.main_view.show(self.window.window());
            return;
        }
        self.resume_content();
        if self.main_view.show(self.window.window()).is_ok() {
            self.resume_admin();
            self.seen();
        } else {
            self.visible = false;
            self.window.global::<State>().set_painting(false);
        }
    }
    fn resume_content(&mut self) {
        if !self.visible {
            self.artwork.restore();
        }
        self.visible = true;
        let ui = self.window.global::<State>();
        ui.set_painting(true);
        self.render_community();
        self.refresh_overlay();
        if let Some(snapshot) = &self.snapshot {
            messages::display(
                &ui,
                snapshot,
                self.account_id,
                &self.inbox.topic_drafts(snapshot),
            );
            if let Some(mark) = self.inbox.reading.and_then(|m| m.resolve(snapshot)) {
                messages::restore(&ui, snapshot, mark);
            }
        }
    }
    // Keep the HWND, draft, settings and independent photo window alive.
    // Recheck the live handle after the native resize/occlusion event burst.
    #[cfg(windows)]
    pub(crate) fn taskbar_changed(&mut self, minimized: bool) {
        use slint::winit_030::WinitWindowAccessor;
        let window = self.window.window();
        if self.account_id == 0
            || self.visible != minimized
            || window.with_winit_window(|w| w.is_minimized()) != Some(Some(minimized))
        {
            return;
        }
        if minimized {
            self.pause_content();
        } else {
            self.desktop.lifecycle(rble_desktop::Lifecycle::Shown);
            self.resume_content();
            self.seen();
        }
    }
    fn pause_content(&mut self) {
        self.dismiss_call_menu();
        self.press(false);
        self.desktop.lifecycle(rble_desktop::Lifecycle::Hidden);
        self.visible = false;
        let ui = self.window.global::<State>();
        ui.set_painting(false);
        ui.set_account_menu(false);
        ui.set_members(ModelRc::default());
        ui.set_lanes(ModelRc::default());
        ui.set_voice_people(ModelRc::default());
        ui.set_topics(ModelRc::default());
        ui.set_posts(ModelRc::default());
        ui.set_pins(ModelRc::default());
        ui.set_picker(false);
        ui.invoke_clear_players();
        crate::media::ornaments::clear(&ui);
        let panel = self.overlay.global::<State>();
        if panel.get_painting() {
            panel.set_skin_revision(panel.get_skin_revision().wrapping_add(1));
            panel.set_skin_epoch(panel.get_skin_epoch().wrapping_add(1));
        }
        self.artwork.suspend(&ui);
        view::release_images();
    }
    pub fn hide(&mut self) {
        if self.account_id == 0 {
            return;
        }
        self.suspend_admin();
        self.close_find();
        if self.visible {
            self.pause_content();
        }
        self.open(0, None);
        let ui = self.window.global::<State>();
        ui.set_about(false);
        ui.set_confirm_logout(false);
        ui.set_removing("".into());
        self.editor.dismiss(&ui);
        self.files.suspend(&self.desktop, &ui);
        let _ = self.window.hide();
        crate::presentation::desktop_visible(false);
    }
    fn active_ui(&self) -> State<'_> {
        if self.account_id == 0 {
            self.login.global::<State>()
        } else {
            self.window.global::<State>()
        }
    }
    fn transmit(&self) {
        let ui = self.window.global::<State>();
        let down = (self.local_down || self.global_down)
            && ui.get_ptt()
            && !ui.get_muted()
            && ui.get_connected();
        if down != ui.get_pressing() {
            ui.set_pressing(down);
            self.dispatch(Command::Press { down });
        }
    }
    pub fn press(&mut self, down: bool) {
        self.local_down = down && self.visible;
        self.transmit();
    }
    pub fn global_key(&mut self, id: u32, down: bool) {
        if self.shortcut.matches(id) {
            self.global_down = down;
            self.transmit();
        }
    }
    fn sync_shortcut(&mut self) {
        let ui = self.window.global::<State>();
        let wanted = ui.get_ptt() && ui.get_connected();
        if !wanted || ui.get_muted() {
            self.global_down = false;
            self.transmit();
        }
        let ok = self.shortcut.set(wanted.then(|| ui.get_hotkey()));
        ui.set_hotkey_ready(ok);
    }
    pub fn change_hotkey(&mut self, id: i32) {
        self.global_down = false;
        self.transmit();
        if platform::CHOICES.get(id as usize).is_none() {
            return;
        }
        self.window.global::<State>().set_hotkey(id);
        self.configure();
    }
    pub fn check(&mut self, action: &str) {
        self.checks.action(action, &self.login, &self.desktop);
    }
    pub fn permission(&mut self, request: platform::MicRequest, allowed: bool) {
        let user = match request {
            platform::MicRequest::Voice(user) => user,
            platform::MicRequest::Test(id) => {
                return self
                    .checks
                    .permission(id, allowed, &self.login, &self.desktop);
            }
        };
        let ui = self.window.global::<State>();
        if user != self.account_id || !ui.get_connected() {
            return;
        }
        if !allowed {
            ui.set_audio_error("麦克风未获授权，请检查系统隐私设置".into());
            return;
        }
        ui.set_audio_error("".into());
        ui.set_muted(false);
        self.configure();
    }
    #[cfg(windows)]
    pub fn game(&self, enabled: bool) {
        let ui = self.window.global::<State>();
        if ui.get_fullscreen() != enabled {
            ui.set_fullscreen(enabled);
            self.sync_admin_media();
        }
    }
    pub fn tune(&mut self) {
        use rble_desktop::VoiceQuality;
        let ui = self.window.global::<State>();
        let tuning = rble_desktop::VoiceTuning {
            quality: match ui.get_voice_quality() {
                0 => VoiceQuality::Economy,
                2 => VoiceQuality::High,
                _ => VoiceQuality::Balanced,
            },
            low_cut: ui.get_low_cut(),
            listen_low_cut: ui.get_listen_low_cut(),
        };
        self.audio.tuning = tuning;
        self.dispatch(Command::Tune { tuning });
    }

    pub fn configure(&mut self) {
        self.global_down = false;
        self.press(false);
        let ui = self.window.global::<State>();
        fn device(model: ModelRc<SharedString>, index: i32) -> String {
            if index <= 0 {
                String::new()
            } else {
                model
                    .row_data(index as usize)
                    .unwrap_or_default()
                    .to_string()
            }
        }
        self.audio = Options {
            tuning: self.audio.tuning,
            input: device(ui.get_inputs(), ui.get_input_index()),
            output: device(ui.get_outputs(), ui.get_output_index()),
            muted: ui.get_muted(),
            deaf: ui.get_deaf(),
            temporary_deaf: false,
            push_to_talk: ui.get_ptt(),
            ptt_key: platform::CHOICES
                .get(ui.get_hotkey() as usize)
                .copied()
                .unwrap_or("F8")
                .into(),
            noise_suppression: ui.get_denoise(),
            echo_cancellation: ui.get_echo(),
            join_sound: ui.get_join_sound(),
            pressed: false,
        };
        self.tray.set_mic(!self.audio.muted);
        self.sync_shortcut();
        self.refresh_overlay();
        self.dispatch(Command::Audio {
            options: self.audio.clone(),
        });
    }
    fn clear_admin(&mut self) {
        self.directory = None;
        self.channel = None;
        if let Some((request, _)) = self.icon_upload.take() {
            self.dispatch(Command::Media {
                action: Box::new(rble_desktop::MediaAction::Cancel { request }),
            });
        }
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        ui.set_channel_icon_busy(false);
        ui.set_channel_icon("".into());
        ui.set_admin_rows(ModelRc::default());
        ui.set_managed("".into());
        ui.set_new_channel("".into());
        ui.set_new_section("".into());
        ui.set_archive("".into());
        ui.set_channel_avatar("".into());
        ui.set_channel_nick("".into());
        ui.set_channel_description("".into());
        ui.set_channel_notice("".into());
        ui.set_channel_voice_only(false);
    }
    pub fn save_profile(&self, nickname: String, bio: String) {
        let ui = self.window.global::<State>();
        if ui.get_profile_saving() || ui.get_panel() != 1 {
            return;
        }
        let request = ui.get_profile_request().wrapping_add(1);
        if self.desktop.dispatch(Command::Profile {
            request: request as u32,
            nickname,
            bio,
        }) {
            ui.set_profile_request(request);
            ui.set_profile_saving(true);
        } else {
            ui.set_error(true);
            ui.set_message("资料未送出，请稍后重试。".into());
        }
    }
    pub fn open(&mut self, panel: i32, target: Option<i64>) {
        if panel == 6 || panel >= 8 {
            self.open_admin(panel);
            return;
        }
        self.press(false);
        if panel != 0 {
            self.close_find();
        }
        let window = self.window.clone_strong();
        let ui = window.global::<State>();
        self.history_target = None;
        self.history.clear();
        ui.set_history(ModelRc::default());
        ui.set_more_history(false);
        ui.set_history_title("".into());
        ui.set_reveal(false);
        ui.set_profile_saving(false);
        if ui.get_panel() == 2 && panel != 2 {
            self.fitting = None;
            ui.set_fitting(false);
            ui.set_fitting_dirty(false);
            ui.set_outfit(Default::default());
        }
        if panel == 5 && ui.get_panel() != 5 {
            ui.set_preferences_section(0);
        }
        ui.set_panel(panel);
        ui.set_error(false);
        ui.set_message("".into());
        match panel {
            0 => self.seen(),
            1 => self.dispatch(Command::Refresh),
            2 => self.dispatch(Command::Inventory),
            3 => self.dispatch(Command::Devices),
            4 => {
                let id = target.unwrap_or(self.account_id);
                if id != self.account_id && !ui.get_can_view_ip() {
                    ui.set_panel(0);
                    return;
                }
                self.history_target = Some(id);
                ui.set_history_title(if id == self.account_id {
                    "本账号连接记录".into()
                } else {
                    format!("成员 {id} · 管理员访问会记录到审计日志").into()
                });
                self.dispatch(Command::History {
                    user_id: Some(id),
                    cursor: 0,
                });
            }
            5 => {
                self.files.action(&self.desktop, &ui, "cache", "");
                ui.set_audio_devices_loaded(false);
                self.dispatch(Command::ListAudio);
                if ui.get_connected() {
                    self.dispatch(Command::Diagnostics);
                }
            }
            _ => {}
        }
    }
    pub fn action(&mut self, action: &str) {
        if matches!(action, "leave" | "logout" | "mute" | "deaf") {
            self.cancel_return();
        }
        let ui = self.window.global::<State>();
        match action {
            "away" if self.account_id > 0 && !ui.get_away_busy() => {
                ui.set_away_busy(self.desktop.dispatch(Command::Away {
                    away: !ui.get_away(),
                }));
                if !ui.get_away_busy() {
                    self.update_error("暂时无法更新状态，请重试。");
                }
            }
            "maximize" => {
                let window = self.window.window();
                window.set_maximized(!window.is_maximized());
            }
            #[cfg(windows)]
            "minimize" => self.window.window().set_minimized(true),
            #[cfg(not(windows))]
            "minimize" => self.main_view.queue_hide(),
            "fit" | "cancel-fit" if ui.get_panel() == 2 && !ui.get_applying() => {
                self.fitting = (action == "fit").then(|| self.equipped.clone());
                self.display_outfit();
            }
            "apply-fit" if ui.get_panel() == 2 && ui.get_fitting_dirty() && !ui.get_applying() => {
                if let Some(ids) = &self.fitting {
                    self.apply_outfit(ids.clone());
                }
            }
            "debug-export" | "debug-clear" | "debug-on" | "debug-off" => {
                use rble_desktop::DebugAction;
                self.dispatch(Command::Debug {
                    action: match action {
                        "debug-export" => DebugAction::Export,
                        "debug-clear" => DebugAction::Clear,
                        "debug-on" => DebugAction::Enable,
                        _ => DebugAction::Disable,
                    },
                });
            }
            "logout" => {
                self.press(false);
                self.dispatch(Command::Logout);
            }
            "resume" => self.dispatch(Command::Resume {
                host: self.login.global::<State>().get_host().into(),
            }),
            "directory" => self.dispatch(Command::RefreshCommunity),
            "refresh" => {
                self.dispatch(Command::Refresh);
                self.dispatch(Command::RefreshCommunity);
            }
            "leave" => {
                ui.set_muted(true);
                self.configure();
                self.dispatch(Command::Leave);
            }
            "mute" => {
                if ui.get_muted() {
                    let request = platform::MicRequest::Voice(self.account_id);
                    if let Some(granted) = platform::authorize_mic(request) {
                        self.permission(request, granted);
                    }
                } else {
                    ui.set_muted(true);
                    self.configure();
                }
            }
            "deaf" => {
                ui.set_deaf(!ui.get_deaf());
                self.configure();
            }
            "cancel-draft" => {
                self.files.reset(&self.desktop, &ui);
                self.reply = None;
                self.editor.reset(&ui);
                messages::reset(&ui);
            }
            "cancel-quote" => {
                self.editor.reply_to(&ui, None);
                self.reply = None;
                ui.set_reply("".into());
            }
            "reopen-audio" => {
                self.global_down = false;
                self.press(false);
                self.dispatch(Command::ReopenAudio);
            }
            "tunnel" => self.dispatch(Command::Tunnel {
                enabled: ui.get_tunnel(),
            }),
            "reload" => self.open(ui.get_panel(), self.history_target),
            "more-history" if ui.get_more_history() && ui.get_panel() == 4 => {
                if let (Some(id), Some(last)) = (self.history_target, self.history.last())
                    && (id == self.account_id || ui.get_can_view_ip())
                {
                    self.dispatch(Command::History {
                        user_id: Some(id),
                        cursor: last.id,
                    });
                }
            }
            "reveal" => {
                ui.set_reveal(!ui.get_reveal());
                view::history(&ui, &self.history);
            }
            _ => {}
        }
    }
    fn display_outfit(&self) {
        let ui = self.window.global::<State>();
        let selection = self.fitting.as_ref().unwrap_or(&self.equipped);
        ui.set_fitting(self.fitting.is_some());
        ui.set_fitting_dirty(selection != &self.equipped);
        ui.set_outfit(view::outfit(&self.inventory, selection));
        view::wardrobe(&ui, &self.inventory, selection);
    }
    fn apply_outfit(&self, grant_ids: Vec<i64>) {
        if self.desktop.dispatch(Command::Wear { grant_ids }) {
            self.window.global::<State>().set_applying(true);
        } else {
            self.update_error("暂时不能保存装扮，请重试。");
        }
    }
    pub fn wear(&mut self, id: &str, direction: i32) {
        let ui = self.window.global::<State>();
        if ui.get_panel() != 2 || ui.get_applying() {
            return;
        }
        let Ok(id) = id.parse::<i64>() else { return };
        let current = self.fitting.as_ref().unwrap_or(&self.equipped);
        let Some(ids) = view::equipment(&self.inventory, current, id, direction) else {
            self.update_error("请检查装扮顺序，头衔和徽章各可佩戴 16 件。");
            return;
        };
        if self.fitting.is_some() {
            self.fitting = Some(ids);
            self.display_outfit();
        } else {
            self.apply_outfit(ids);
        }
    }
    pub fn update(&mut self, event: Update) {
        let window = self.window.clone_strong();
        let ui = window.global::<State>();
        match event {
            Update::Appearance { theme } => self.appearance(*theme),
            Update::ConnectionCheck { .. } | Update::SoundCheck { .. } => {
                self.checks.update(event, &self.login)
            }
            Update::Debug {
                enabled,
                action,
                path,
            } => {
                ui.set_debug_enabled(enabled);
                if matches!(action, rble_desktop::DebugAction::Clear) {
                    ui.set_error(false);
                    ui.set_message("已清空本机诊断记录。".into());
                }
                if let Some(path) = path {
                    crate::media::export_debug(path);
                }
            }
            Update::Files { event } => self.library_update(event),
            Update::Media {
                event:
                    rble_desktop::MediaEvent::Done {
                        request,
                        icon_upload_id,
                        ..
                    },
            } if self
                .icon_upload
                .as_ref()
                .is_some_and(|(key, _)| key == &request) =>
            {
                let Some((_, instance)) = self.icon_upload.take() else {
                    return;
                };
                if let Some(window) = &self.admin {
                    let admin = window.global::<State>();
                    admin.set_channel_icon_busy(false);
                    if admin.get_panel() == 6 && admin.get_managed() == instance.as_str() {
                        if let Some(id) = icon_upload_id {
                            admin.set_channel_icon(id.to_string().into());
                        } else {
                            self.admin_error("频道头像上传失败，原头像仍然保留。");
                        }
                    }
                }
            }
            Update::Media {
                event:
                    rble_desktop::MediaEvent::Done {
                        request, cosmetic, ..
                    },
            } if self.catalog.upload.as_deref() == Some(request.as_str()) => {
                if let Some(window) = &self.admin {
                    self.catalog.uploaded(&window.global::<State>(), cosmetic);
                }
            }
            Update::Media { event } => {
                if let rble_desktop::MediaEvent::Ready { enabled, .. } = &event {
                    self.overlay.global::<State>().set_media_ready(*enabled);
                }
                self.files.update(
                    &self.desktop,
                    self.window.window(),
                    &ui,
                    event,
                    self.snapshot.as_ref().map(|s| &s.channel),
                );
                self.sync_admin_media();
            }
            Update::Ready { host, resumable } => {
                let login = self.login.global::<State>();
                login.set_host(host.into());
                login.set_resumable(resumable);
            }
            Update::Busy { active } => {
                if active {
                    self.check("close");
                }
                self.login.global::<State>().set_busy(active);
            }
            Update::PasswordReset { message } => {
                let login = self.login.global::<State>();
                login.set_login_mode(0);
                login.set_error(false);
                login.set_message(message.into());
            }
            Update::ProfileResult { request, success } => {
                if ui.get_profile_saving() && ui.get_profile_request() as u32 == request {
                    ui.set_profile_saving(false);
                    if success && ui.get_panel() == 1 {
                        self.open(0, None);
                    }
                }
            }
            Update::MemberCard { request, card } => {
                if request == self.card_request && ui.get_card_open() {
                    ui.set_card_loading(false);
                    if let Some(card) = card {
                        let version = card.client_version.unwrap_or_default();
                        let platform = match version.split_once('-').map(|v| v.0) {
                            Some("win") => "windows",
                            Some("mac") => "macos",
                            Some("watch") => "watchos",
                            Some(p @ ("android" | "ios")) => p,
                            _ => "",
                        };
                        ui.set_card(crate::Member {
                            name: card.nickname.as_str().into(),
                            letter: rble_desktop::emoji::initial(&card.nickname).into(),
                            level: format!("Lv.{}", card.level).into(),
                            away: card.away,
                            picture: crate::media::avatar(card.avatar_asset_id),
                            labels: view::labels(&card.equipment),
                            location: card.location.map(|v| v.label.into()).unwrap_or_default(),
                            platform: platform.into(),
                            mine: card.id == self.account_id,
                            ..Default::default()
                        });
                        ui.set_card_version(version.into());
                        ui.set_card_cover(crate::media::cover(card.cover_asset_id));
                    }
                }
            }
            Update::Account { user } => {
                ui.set_away_busy(false);
                ui.set_away(user.away);
                let opening = self.account_id == 0;
                if opening {
                    crate::mentions::start();
                    let login = self.login.global::<State>();
                    ui.set_host(login.get_host());
                    login.set_signed_in(true);
                    login.set_about(false);
                    login.set_message("".into());
                    login.set_login_mode(0);
                    ui.set_error(false);
                    ui.set_message("".into());
                }
                self.account_id = user.id;
                ui.set_avatar(crate::media::avatar(user.avatar_asset_id));
                ui.set_cover(crate::media::cover(user.cover_asset_id));
                let equipped = serde_json::from_value(user.equipment).unwrap_or_default();
                ui.set_own_style(view::labels(&equipped));
                ui.set_initial(rble_desktop::emoji::initial(&user.nickname).into());
                ui.set_username(user.username.into());
                ui.set_nickname(user.nickname.into());
                ui.set_bio(user.bio.into());
                ui.set_level(format!("Lv.{} · {} XP", user.level, user.xp).into());
                let mask = user.permissions.parse::<u64>().unwrap_or(0);
                ui.set_upload_avatar(mask & (1 << 11) != 0);
                ui.set_can_view_ip(mask & (1 << 18) != 0);
                ui.set_can_manage(mask & (1 << 19) != 0);
                let catalog = mask & (1 << 5) != 0;
                let grant = mask & (1 << 6) != 0;
                ui.set_can_catalog(catalog);
                ui.set_can_grant(grant);
                ui.set_can_plugins(mask & (1 << 16) != 0);
                ui.set_can_bots(mask & (1 << 17) != 0);
                ui.set_can_release(mask & (1 << 15) != 0);
                ui.set_can_configure(mask & (1 << 14) != 0);
                ui.set_can_preview_others(mask & 6 == 6);
                self.admin_access(user.id, mask, user.roles);
                ui.set_signed_in(true);
                if opening {
                    ui.set_overlay(true);
                    self.show();
                    let _ = self.login.hide();
                }
                if !ui.get_can_view_ip()
                    && self.history_target.is_some_and(|id| id != self.account_id)
                {
                    self.open(0, None);
                }
            }
            Update::SignedOut => {
                ui.set_tables(ModelRc::default());
                self.cancel_return();
                crate::mentions::clear();
                self.appearance(Default::default());
                self.close_admin();
                self.dismiss_call_menu();
                self.set_pending_mute(None);
                self.manager = Default::default();
                ui.set_can_admin(false);
                ui.set_can_catalog(false);
                ui.set_can_grant(false);
                ui.set_can_plugins(false);
                ui.set_can_bots(false);
                ui.set_can_configure(false);
                ui.set_can_release(false);
                ui.set_can_preview_others(false);
                self.global_down = false;
                self.local_down = false;
                self.shortcut.set(None);
                self.float(false);
                self.inbox = Default::default();
                ui.set_details(false);
                self.joined_at = None;
                ui.set_browsing(-1);
                ui.set_destination("".into());
                ui.set_peer_initial("".into());
                ui.set_peer_portrait(Default::default());
                ui.set_current(-1);
                self.clear_chat();
                self.clear_admin();
                ui.set_hotkey_ready(false);
                ui.set_about(false);
                ui.set_account_menu(false);
                ui.set_game(false);
                ui.set_can_manage(false);
                ui.set_signed_in(false);
                ui.set_media_ready(false);
                ui.set_own_style(Default::default());
                ui.set_painting(false);
                crate::media::ornaments::clear(&ui);
                ui.set_cache_size("".into());
                ui.set_cache_busy(false);
                ui.set_avatar_busy(false);
                ui.set_upload_avatar(false);
                ui.set_avatar("".into());
                ui.set_cover("".into());
                ui.set_card_cover("".into());
                ui.set_initial("".into());
                self.files = Default::default();
                self.library = Default::default();
                ui.set_library_rows(ModelRc::default());
                ui.set_file_label("".into());
                ui.set_file_status("".into());
                ui.set_folder_name("".into());
                ui.set_file_delete("".into());
                ui.set_connected(false);
                ui.set_online(false);
                ui.set_phase("offline".into());
                ui.set_tunnel(false);
                ui.set_members(ModelRc::default());
                ui.set_lanes(ModelRc::default());
                ui.set_inbox_query("".into());
                ui.set_inbox_filter(0);
                ui.set_away(false);
                ui.set_away_busy(false);
                ui.set_card_open(false);
                ui.set_card_id("".into());
                ui.set_card_version("".into());
                ui.set_card(Default::default());
                ui.set_unread_channels(0);
                ui.set_unread_direct(0);
                ui.set_voice_people(ModelRc::default());
                ui.set_voice_instance("".into());
                ui.set_devices(ModelRc::default());
                ui.set_wardrobe(ModelRc::default());
                ui.set_can_view_ip(false);
                ui.set_nickname("".into());
                ui.set_bio("".into());
                ui.set_username("".into());
                ui.set_level("".into());
                ui.set_audio_error("".into());
                ui.set_channel_name("".into());
                ui.set_ptt(false);
                ui.set_muted(true);
                ui.set_deaf(false);
                ui.set_pressing(false);
                ui.set_removing("".into());
                ui.set_confirm_logout(false);
                self.tray.set_connected(false);
                self.tray.set_mic(false);
                self.room = None;
                self.active.clear();
                self.inventory.clear();
                self.equipped.clear();
                self.fitting = None;
                ui.set_fitting(false);
                ui.set_fitting_dirty(false);
                ui.set_applying(false);
                ui.set_outfit(Default::default());
                self.account_id = 0;
                self.audio = Options::listen_only();
                self.open(0, None);
                self.visible = false;
                self.login.global::<State>().set_signed_in(false);
                let _ = self.login_view.show(self.login.window());
                let _ = self.window.hide();
                view::release_images();
            }
            Update::Devices { items } => {
                let rows = items
                    .into_iter()
                    .map(|device| ListRow {
                        title: format!("{}  ·  {}", device.platform, device.app_version).into(),
                        subtitle: format!(
                            "图标库 {}  ·  登录于 {}",
                            device.icon_pack_version,
                            view::stamp(device.created_at)
                        )
                        .into(),
                        key: device.id.into(),
                        active: device.current,
                        ..ListRow::default()
                    })
                    .collect::<Vec<_>>();
                ui.set_devices(ModelRc::new(VecModel::from(rows)));
            }
            Update::Quality { state } => {
                if ui.get_panel() == 5 && ui.get_connected() && self.visible {
                    let playback = state.playback;
                    let duration = playback.received_ms + playback.concealed_ms;
                    let ratio = if duration == 0 {
                        "—".to_string()
                    } else {
                        format!(
                            "{:.2}%",
                            100. * playback.concealed_ms as f64 / duration as f64
                        )
                    };
                    ui.set_playback(
                        format!(
                            "接收端补帧 {ratio}     已回收积压 {} ms",
                            playback.recovered_ms
                        )
                        .into(),
                    );
                    let ms = |us: Option<u64>| {
                        us.map_or_else(
                            || "—".to_string(),
                            |us| format!("{:.1} ms", us as f64 / 1000.),
                        )
                    };
                    ui.set_driver(
                        format!(
                            "采集 {}     播放 {}     设备缓冲异常 {} 次",
                            ms(playback.input_us),
                            ms(playback.output_us),
                            playback.driver_xruns
                        )
                        .into(),
                    );
                    let state = state.network;
                    ui.set_local_drops(
                        format!(
                            "本机队列丢包     发送 {}     接收 {}",
                            state.local_send_drops, state.local_receive_drops
                        )
                        .into(),
                    );
                    let rtt = if ui.get_udp() {
                        state.udp_rtt_ms
                    } else {
                        state.tcp_rtt_ms
                    };
                    let path = if ui.get_udp() { "UDP" } else { "TCP" };
                    let delay = match rtt {
                        None => "测量中".to_owned(),
                        Some(0) => "< 1 ms".to_owned(),
                        Some(n) => format!("{n} ms"),
                    };
                    let packets = u64::from(state.uplink_good) + u64::from(state.uplink_lost);
                    let loss = if packets == 0 {
                        "—".to_owned()
                    } else {
                        format!(
                            "{:.1}%",
                            100.0 * f64::from(state.uplink_lost) / packets as f64
                        )
                    };
                    ui.set_quality(
                        format!(
                            "{path} 往返 {delay}     上行丢包 {loss}     自动回退 {} 次",
                            state.udp_fallbacks
                        )
                        .into(),
                    );
                }
            }
            Update::AudioDevices { items } => {
                ui.set_audio_devices_loaded(true);
                let (inputs, first) = view::device_options(items.inputs, &self.audio.input);
                let (outputs, second) = view::device_options(items.outputs, &self.audio.output);
                ui.set_inputs(inputs);
                ui.set_outputs(outputs);
                ui.set_input_index(first);
                ui.set_output_index(second);
            }
            Update::History {
                user_id,
                cursor,
                more,
                items,
            } => {
                self.admin_history(user_id, cursor, more, &items);
                if self.visible
                    && self.history_target == Some(user_id)
                    && ui.get_panel() == 4
                    && (user_id == self.account_id || ui.get_can_view_ip())
                    && self.history.last().map_or(0, |v| v.id) == cursor
                {
                    ui.set_more_history(more);
                    self.history.extend(items);
                    view::history(&ui, &self.history);
                }
            }
            Update::Inventory { items, equipped } => {
                self.inventory = items;
                self.equipped = equipped;
                self.fitting = None;
                ui.set_applying(false);
                self.display_outfit();
            }
            Update::Voice { phase, room } => {
                self.files.mute(phase != "offline");
                let connected = room.is_some();
                if !connected || self.room.as_ref().map(|r| r.udp) != room.as_ref().map(|r| r.udp) {
                    ui.set_quality("".into());
                    ui.set_playback("".into());
                    ui.set_driver("".into());
                    ui.set_local_drops("".into());
                    if connected && ui.get_panel() == 5 && self.visible {
                        self.dispatch(Command::Diagnostics);
                    }
                }
                if let Some(r) = room.as_ref() {
                    if self
                        .joined_at
                        .as_ref()
                        .is_none_or(|(id, _)| *id != r.current)
                    {
                        let at = view::stamp(time::OffsetDateTime::now_utc().unix_timestamp());
                        self.joined_at = Some((
                            r.current,
                            at.split_whitespace().last().unwrap_or("—").to_owned(),
                        ));
                    }
                } else if phase == "offline" {
                    self.joined_at = None;
                }
                ui.set_phase(phase.into());
                if phase == "offline" {
                    self.audio.muted = true;
                    ui.set_muted(true);
                    self.tray.set_mic(false);
                }
                ui.set_connected(connected);
                self.tray.set_connected(connected);
                if !connected {
                    self.active.clear();
                    self.press(false);
                    ui.set_current(-1);
                }
                if room.is_none() {
                    self.close_floating_call_menu();
                }
                self.room = room;
                self.after_voice(phase);
                self.render_people();
                self.sync_shortcut();
                self.refresh_overlay();
            }
            Update::Speaking { sessions } => {
                self.active = sessions;
                self.refresh_speakers();
                if self.visible {
                    view::speakers(&ui, &self.active);
                }
            }
            Update::Audio { state } => {
                ui.set_audio_error(
                    if state.input_error {
                        "麦克风不可用，检查权限或选择输入设备"
                    } else if state.output_error {
                        "扬声器不可用，点击选择输出设备"
                    } else {
                        ""
                    }
                    .into(),
                );
            }
            Update::Preferences {
                options,
                resumable,
                restored,
                member_lists,
            } => {
                self.after_login(resumable, restored);
                self.inbox.folded = member_lists.folded;
                ui.set_details(member_lists.details);
                ui.set_hotkey(
                    platform::CHOICES
                        .iter()
                        .position(|s| *s == options.ptt_key)
                        .unwrap_or(0) as i32,
                );
                ui.set_muted(options.muted);
                ui.set_deaf(options.deaf);
                ui.set_ptt(options.push_to_talk);
                ui.set_echo(options.echo_cancellation);
                ui.set_join_sound(options.join_sound);
                ui.set_denoise(options.noise_suppression);
                ui.set_voice_quality(match options.tuning.quality {
                    rble_desktop::VoiceQuality::Economy => 0,
                    rble_desktop::VoiceQuality::Balanced => 1,
                    rble_desktop::VoiceQuality::High => 2,
                });
                ui.set_low_cut(options.tuning.low_cut);
                ui.set_listen_low_cut(options.tuning.listen_low_cut);
                let (inputs, i) = view::device_options(Vec::new(), &options.input);
                let (outputs, o) = view::device_options(Vec::new(), &options.output);
                ui.set_inputs(inputs);
                ui.set_outputs(outputs);
                ui.set_input_index(i);
                ui.set_output_index(o);
                self.audio = options;
            }
            Update::Community { items } => {
                self.community(items);
                self.after_directory();
            }
            Update::VoicePreview { destination, items } => self.voice_excerpt(destination, items),
            Update::Targets { request, items } => self.editor.choices(&ui, request, items),
            Update::Direct {
                request,
                destination,
            } => self.direct(request, destination),
            Update::Forward { request, success } => {
                self.files.forwarded(&self.desktop, &ui, request, success)
            }
            Update::TopicGone { destination } => self.topic_gone(destination),
            Update::Management { request, data } => {
                self.admin_reply(request, data);
            }
            Update::Messages {
                snapshot,
                reading,
                follow,
            } => self.messages(snapshot, reading, follow),
            Update::MessageSearch {
                destination,
                result,
            } => self.search_result(destination, result),
            Update::MessagePosition {
                destination,
                target,
                origin,
            } => self.message_position(destination, target, origin),
            Update::Submission { nonce, success } => {
                if self.pending.as_deref() == Some(nonce.as_str()) {
                    self.pending = None;
                    ui.set_pending(false);
                    if success && !ui.get_thread_source().is_empty() {
                        ui.set_thread_source("".into());
                        ui.set_topic_title("".into());
                        ui.set_topic_tags("".into());
                        ui.set_show_topics(true);
                    } else if success {
                        self.reply = None;
                        self.files.reset(&self.desktop, &ui);
                        self.editor.reset(&ui);
                        messages::reset(&ui);
                    }
                } else {
                    self.submitted_away(&nonce, success);
                }
            }
            Update::AdminDirectory { directory } => {
                let Some(window) = &self.admin else { return };
                let ui = window.global::<State>();
                if ui.get_can_manage() && ui.get_panel() == 6 {
                    if !directory
                        .channels
                        .iter()
                        .any(|c| c.instance == ui.get_managed().as_str())
                    {
                        self.channel = None;
                        ui.set_managed("".into());
                        ui.set_archive("".into());
                    }
                    self.directory = Some(directory);
                    self.render_admin();
                }
            }
            Update::ChannelProfile { channel } => {
                let Some(window) = &self.admin else { return };
                let ui = window.global::<State>();
                if ui.get_can_manage()
                    && ui.get_panel() == 6
                    && ui.get_managed() == channel.instance.as_str()
                {
                    ui.set_channel_nick(channel.profile.nickname.as_str().into());
                    ui.set_channel_avatar(channel.profile.avatar.as_str().into());
                    ui.set_channel_icon(
                        channel
                            .icon_upload_id
                            .map(|n| n.to_string().into())
                            .unwrap_or_default(),
                    );
                    ui.set_channel_notice(channel.profile.announcement.as_str().into());
                    ui.set_channel_description(channel.profile.description.as_str().into());
                    ui.set_channel_forum(channel.profile.mode == chat::Mode::Forum);
                    ui.set_channel_voice_only(channel.profile.mode == chat::Mode::VoiceOnly);
                    self.channel = Some(channel);
                }
            }
            Update::TablePreview { table } => {
                if self.account_id != 0 && self.visible {
                    messages::update_table(&ui, table);
                }
            }
            Update::ReleaseChanged => self.release_changed(),
            Update::Events { online } => ui.set_online(online),
            Update::Mention {
                destination,
                message,
            } => self.mention(destination, message),
            Update::AdminFeedback { success, message } => {
                if let Some(window) = &self.admin {
                    let ui = window.global::<State>();
                    ui.set_error(!success);
                    ui.set_message(message.into());
                }
            }
            Update::Notice { message } => {
                let ui = self.active_ui();
                ui.set_error(false);
                ui.set_message(message.into());
            }
            Update::Failure { message } => {
                ui.set_away_busy(false);
                ui.set_applying(false);
                let ui = self.active_ui();
                ui.set_error(true);
                ui.set_message(message.into());
            }
        }
    }
}

impl Controller {
    #[cfg(feature = "preview")]
    pub(crate) fn test_session(&self) -> Option<u32> {
        self.room.as_ref().map(|r| r.session)
    }

    pub fn skin_ready(&self) {
        let floating = self.overlay.global::<State>();
        if floating.get_painting() {
            floating.set_skin_revision(floating.get_skin_revision().wrapping_add(1));
        }
        if let Some(window) = &self.admin {
            let ui = window.global::<State>();
            ui.set_skin_revision(ui.get_skin_revision().wrapping_add(1));
        }
        let ui = self.window.global::<State>();
        ui.set_skin_revision(ui.get_skin_revision().wrapping_add(1));
    }
    pub fn decoration(&self, key: rble_desktop::DecorationKey) -> bool {
        let ui = self.window.global::<State>();
        (self.visible || (!key.motion && self.overlay.global::<State>().get_painting()))
            && ui.get_media_ready()
            && (!key.motion || (!ui.get_playing() && ui.get_theme_animations()))
            && self.desktop.dispatch(Command::Media {
                action: Box::new(rble_desktop::MediaAction::Decoration { key }),
            })
    }
    pub fn preview(&mut self, target: rble_desktop::Preview) {
        if self.visible && self.window.global::<State>().get_media_ready() {
            self.files.preview(&self.desktop, target);
        }
    }
    pub fn file(&mut self, op: &str, value: &str) {
        if !self.visible {
            return;
        }
        let ui = self.window.global::<State>();
        let can_forward = |p: &&rble_desktop::Place| {
            matches!(p.mode, chat::Mode::Mixed | chat::Mode::Direct)
                && p.id.is_some_and(|id| id as i32 != ui.get_browsing())
                && p.preview.can_browse
        };
        match op {
            "choose" if ui.get_viewing() => {
                let rows = self
                    .inbox
                    .places
                    .iter()
                    .filter(can_forward)
                    .map(|p| ListRow {
                        title: p.name.as_str().into(),
                        initial: if p.mode == chat::Mode::Direct {
                            rble_desktop::emoji::initial(&p.name).into()
                        } else {
                            Default::default()
                        },
                        portrait: view::portrait(p.preview.portrait.as_ref()),
                        key: p.instance.as_str().into(),
                        subtitle: if p.mode == chat::Mode::Direct {
                            "私聊"
                        } else {
                            "频道"
                        }
                        .into(),
                        ..Default::default()
                    })
                    .collect::<Vec<_>>();
                ui.set_destinations(ModelRc::new(VecModel::from(rows)));
                self.files.choosing(&ui, true);
            }
            "forward" if ui.get_choosing() => {
                if let Some(place) = self
                    .inbox
                    .places
                    .iter()
                    .filter(can_forward)
                    .find(|p| p.instance == value)
                    && let Some(channel) = place.id
                {
                    self.files.forward(
                        &self.desktop,
                        &ui,
                        chat::Destination {
                            channel,
                            instance: place.instance.clone(),
                            topic: None,
                        },
                    );
                }
            }
            "resize" => self.files.resize(self.window.window()),
            _ => self.files.action(&self.desktop, &ui, op, value),
        }
    }
    #[cfg(any(target_os = "macos", windows))]
    pub fn selection(&self, kind: &str) -> Option<(i64, u64)> {
        let ui = self.window.global::<State>();
        (self.visible
            && self.account_id > 0
            && ui.get_media_ready()
            && (if kind == "cosmetic" {
                let ui = self.admin.as_ref()?.global::<State>();
                ui.get_panel() == 11
                    && ui.get_catalog_edit()
                    && ui.get_can_catalog()
                    && !ui.get_catalog_busy()
                    && !ui.get_catalog_uploading()
                    && ui.get_catalog_confirm().is_empty()
                    && !ui.get_uploading()
                    && !ui.get_avatar_busy()
            } else if kind == "channel-icon" {
                let ui = self.admin.as_ref()?.global::<State>();
                ui.get_panel() == 6
                    && ui.get_can_manage()
                    && self.icon_upload.is_none()
                    && !ui.get_uploading()
                    && !ui.get_avatar_busy()
                    && self.channel.as_ref()?.instance == ui.get_managed().as_str()
            } else if matches!(kind, "avatar" | "cover") {
                ui.get_can_avatar() && ui.get_panel() == 1
            } else {
                ui.get_allow_file() && ui.get_panel() == 0
            }))
        .then_some((
            self.account_id,
            if matches!(kind, "cosmetic" | "channel-icon") {
                u64::from(self.admin_serial)
            } else {
                self.files.generation
            },
        ))
    }
    #[cfg(any(target_os = "macos", windows))]
    pub fn selected_images(&mut self, context: (i64, u64), paths: Vec<std::path::PathBuf>) {
        if self.selection("image") == Some(context) {
            self.files.select_images(
                &self.desktop,
                &self.window.global::<State>(),
                paths,
                self.snapshot.as_ref().map(|s| &s.channel),
            );
        }
    }
    #[cfg(any(target_os = "macos", windows))]
    pub fn selected(&mut self, kind: &str, context: (i64, u64), path: std::path::PathBuf) {
        if self.selection(kind) == Some(context) {
            if kind == "cosmetic" {
                return self.upload_art(path);
            }
            if kind == "channel-icon" {
                let (Some(c), Some(window)) = (&self.channel, &self.admin) else {
                    return;
                };
                let request = chat::nonce();
                let instance = c.instance.clone();
                let action = rble_desktop::MediaAction::ChannelIcon {
                    request: request.clone(),
                    instance: instance.clone(),
                    path,
                };
                if self.desktop.dispatch(Command::Media {
                    action: Box::new(action),
                }) {
                    self.icon_upload = Some((request, instance));
                    window.global::<State>().set_channel_icon_busy(true);
                } else {
                    self.admin_error("当前有其他上传任务，请稍后重试。");
                }
                return;
            }
            self.files.start(
                &self.desktop,
                &self.window.global::<State>(),
                kind,
                Some(path),
                self.snapshot.as_ref().map(|s| &s.channel),
            );
        }
    }
    #[cfg(any(target_os = "macos", windows))]
    pub fn begin_paste(&mut self) -> Option<(i64, u64)> {
        let stamp = self.selection("image")?;
        self.files.pasting = true;
        self.window.global::<State>().set_uploading(true);
        Some(stamp)
    }
    #[cfg(any(target_os = "macos", windows))]
    pub fn pasted(&mut self, stamp: (i64, u64), result: Result<crate::media::Paste, &'static str>) {
        use crate::media::Paste;
        if (self.account_id, self.files.generation) != stamp || !self.files.pasting {
            return;
        }
        self.files.pasting = false;
        let ui = self.window.global::<State>();
        ui.set_uploading(false);
        if self.selection("image") != Some(stamp) {
            return;
        }
        match result {
            Ok(Paste::Files(files)) => self.selected_images(stamp, files),
            Ok(Paste::Photo(photo)) => {
                if let Some(view) = &self.snapshot {
                    self.files
                        .start_paste(&self.desktop, &ui, &view.channel, photo);
                }
            }
            Err(reason) => self.update_error(reason),
        }
    }
    fn clear_chat(&mut self) {
        let ui = self.window.global::<State>();
        self.inbox.trail.clear();
        self.inbox.reading = None;
        self.files.reset(&self.desktop, &ui);
        self.editor.dismiss(&ui);
        self.files.suspend(&self.desktop, &ui);
        self.snapshot = None;
        self.editor.aliases = Default::default();
        self.reply = None;
        self.pending = None;
        messages::clear(&self.window.global::<State>());
    }
    fn chat(&self, action: ChatAction) -> bool {
        let Some(view) = &self.snapshot else {
            return false;
        };
        let request = ChatRequest {
            channel: view.channel.id,
            instance: view.channel.instance.clone(),
            topic: view.topic.as_ref().map(|t| t.id),
            action,
        };
        let ok = self.desktop.dispatch(Command::Chat {
            request: Box::new(request),
        });
        if !ok {
            self.update_error("消息队列忙，请稍后重试。")
        }
        ok
    }
    pub(crate) fn update_error(&self, message: &str) {
        let ui = self.active_ui();
        ui.set_error(true);
        ui.set_message(message.into());
    }
    pub fn send(&mut self) {
        let ui = self.window.global::<State>();
        let posting = ui.get_forum()
            && ui.get_topic().key.is_empty()
            && ui.get_composing()
            && ui.get_can_start();
        if self.pending.is_some() || (!ui.get_can_send() && !posting) || ui.get_uploading() {
            return;
        }
        let Some(mut body) = messages::draft(&ui) else {
            return;
        };
        body.text = self.editor.aliases.wire(body.text);
        body.attachments = self.files.parts();
        let nonce = chat::nonce();
        if posting {
            self.start_topic(
                None,
                Some(chat::Send {
                    nonce,
                    body,
                    reply_to: None,
                }),
            );
            return;
        }
        let action = if let Ok(id) = ui.get_editing().parse::<i64>() {
            ChatAction::Edit {
                id,
                nonce: nonce.clone(),
                body,
            }
        } else {
            ChatAction::Send {
                message: chat::Send {
                    nonce: nonce.clone(),
                    body,
                    reply_to: self.reply,
                },
            }
        };
        if self.chat(action) {
            ui.set_pending(true);
            ui.set_message("".into());
            self.pending = Some(nonce);
        }
    }
    pub fn post(&mut self, op: &str, key: &str) {
        let ui = self.window.global::<State>();
        match op {
            "table" => {
                if self.visible && self.account_id != 0 && ui.get_panel() == 0 {
                    self.dispatch(Command::TablePreview { code: key.into() });
                }
                return;
            }
            "more" | "thread" | "start" | "topic-pin" | "topic-lock" | "topic-archive" => {
                return self.discuss(op, key);
            }
            "seen" => {
                self.seen();
                return;
            }
            "remember" => {
                if self.visible
                    && ui.get_panel() == 0
                    && !ui.get_pins_visible()
                    && !ui.get_show_topics()
                    && let Some(page) = &self.snapshot
                {
                    let id = key.parse().ok();
                    let offset = ui.get_reading_offset();
                    let latest = self
                        .inbox
                        .reading
                        .map(|m| m.latest)
                        .or_else(|| page.messages.last().map(|m| m.id));
                    if self.chat(ChatAction::Remember { id, offset }) {
                        self.inbox.reading =
                            id.zip(latest)
                                .map(|(id, latest)| rble_desktop::ReadingPosition {
                                    id,
                                    offset,
                                    latest,
                                });
                    }
                }
                return;
            }
            "latest" => {
                self.close_find();
                self.inbox.trail.clear();
                if let Some(view) = &self.snapshot {
                    messages::position(&ui, view, None, None);
                }
                return;
            }
            "show-find" if ui.get_can_find() => {
                ui.set_picker(false);
                ui.set_pins_visible(false);
                ui.set_finding(true);
                ui.set_find_focus(ui.get_find_focus().wrapping_add(1));
                return;
            }
            "close-find" => {
                self.close_find();
                return;
            }
            "find" if ui.get_finding() => {
                if !self.chat(ChatAction::Find {
                    request: ui.get_find_request() as u32,
                    query: key.to_owned(),
                }) {
                    ui.set_find_busy(false);
                }
                return;
            }
            "find-older" | "find-newer" if ui.get_finding() && ui.get_find_total() > 0 => {
                self.chat(ChatAction::FindStep {
                    request: ui.get_find_request() as u32,
                    older: op == "find-older",
                });
                return;
            }
            "older" => {
                if self.visible
                    && ui.get_panel() == 0
                    && !ui.get_pins_visible()
                    && !ui.get_finding()
                    && !ui.get_restoring()
                    && !ui.get_show_topics()
                    && let Ok(cursor) = key.parse()
                    && self.snapshot.as_ref().and_then(|v| v.before) == Some(cursor)
                {
                    self.chat(ChatAction::Older {
                        before: Some(cursor),
                    });
                }
                return;
            }
            "refresh" => {
                self.chat(ChatAction::Reload);
                return;
            }
            _ => {}
        }
        let Ok(id) = key.parse::<i64>() else { return };
        let Some(view) = &self.snapshot else { return };
        if op == "return" {
            if self.inbox.trail.last() == Some(&id) {
                self.inbox.trail.pop();
                messages::position(&ui, view, Some(id), self.inbox.trail.last().copied());
            }
            return;
        }
        let Some(item) = view.messages.iter().chain(&view.pins).find(|m| m.id == id) else {
            return;
        };
        if op == "original" {
            self.chat(ChatAction::Locate { id, origin: None });
            return;
        }
        let Some(content) = &item.content else { return };
        match op {
            "copy-code" | "copy-device" | "copy"
                if content.runs.first().is_some_and(|r| r.assist.is_some()) =>
            {
                let Some(invite) = content.runs.first().and_then(|run| run.assist.as_ref()) else {
                    return;
                };
                let (text, feedback) = match op {
                    "copy-code" => (invite.code.as_str(), "已复制验证码"),
                    "copy-device" => (invite.device.as_str(), "已复制设备 ID"),
                    _ => (content.text.as_str(), "已复制邀请消息"),
                };
                if extensions::copy_private(text) {
                    ui.set_error(false);
                    ui.set_message(feedback.into());
                } else {
                    self.update_error("无法复制，请重试。");
                }
            }
            #[cfg(any(windows, target_os = "macos"))]
            "copy" => {
                let text = content
                    .runs
                    .iter()
                    .map(|r| r.text.as_str())
                    .collect::<String>();
                if !text.is_empty()
                    && arboard::Clipboard::new()
                        .and_then(|mut clipboard| clipboard.set_text(text))
                        .is_err()
                {
                    self.update_error("无法复制消息，请重试。");
                }
            }
            "locate" => {
                if let Some(quote) = &item.quote {
                    self.chat(ChatAction::Locate {
                        id: quote.id,
                        origin: Some(id),
                    });
                }
            }
            "edit"
                if self.account_id == item.author
                    && view.access.send
                    && content.card.is_none()
                    && self.pending.is_none() =>
            {
                self.reply = None;
                self.files.reset(&self.desktop, &ui);
                self.files.edit(&ui, &content.attachments);
                messages::edit(&ui, item);
                self.editor.restore(&ui, content);
            }
            "reply" if view.access.send && self.pending.is_none() => {
                if !ui.get_editing().is_empty() {
                    self.files.reset(&self.desktop, &ui);
                    self.editor.reset(&ui);
                    messages::reset(&ui)
                }
                self.reply = Some(id);
                self.editor.reply_to(
                    &ui,
                    (item.author != self.account_id).then_some((item.author, &item.nickname)),
                );
                let title = content.card.as_ref().map_or_else(
                    || {
                        if content.runs.first().is_some_and(|run| run.assist.is_some()) {
                            rble_desktop::links::UU_LABEL
                        } else {
                            content.text.as_str()
                        }
                    },
                    |card| card.title.as_str(),
                );
                ui.set_reply(
                    format!(
                        "{}  ·  {}",
                        item.nickname,
                        title.lines().next().unwrap_or_default()
                    )
                    .into(),
                );
                ui.set_pins_visible(false);
            }
            "pin" if view.access.pin => {
                self.chat(ChatAction::Pin {
                    id,
                    pinned: !item.pinned,
                });
            }
            "withdraw" if item.author == self.account_id || view.access.moderate => {
                self.chat(ChatAction::Withdraw { id });
            }
            _ => {}
        }
    }
    pub fn emoji(&self, value: &str) {
        let ui = self.window.global::<State>();
        ui.set_draft(format!("{}{value}", ui.get_draft()).into());
        ui.set_picker(false);
    }
    fn render_admin(&self) {
        let Some(dir) = self.directory.as_ref() else {
            return;
        };
        let mut rows = Vec::new();
        let mut remaining: std::collections::BTreeMap<_, _> = dir
            .channels
            .iter()
            .map(|c| (c.instance.as_str(), c))
            .collect();
        let row = |c: &chat::Listing| ListRow {
            key: c.instance.as_str().into(),
            title: if c.nickname.is_empty() {
                c.name.as_str().into()
            } else {
                c.nickname.as_str().into()
            },
            subtitle: if c.mode == chat::Mode::Forum {
                "文字论坛"
            } else if c.mode == chat::Mode::VoiceOnly {
                "纯语音"
            } else {
                "语音与文字"
            }
            .into(),
            active: dir.layout.default_channel.as_ref() == Some(&c.instance),
            ..Default::default()
        };
        for (n, section) in dir.layout.sections.iter().enumerate() {
            rows.push(ListRow {
                key: format!("section-{n}").into(),
                title: section.title.as_str().into(),
                badge: true,
                ..Default::default()
            });
            for key in &section.channels {
                if let Some(c) = remaining.remove(key.as_str()) {
                    rows.push(row(c));
                }
            }
        }
        if !remaining.is_empty() {
            rows.push(ListRow {
                badge: true,
                title: "未分类".into(),
                ..Default::default()
            });
            for c in &dir.channels {
                if remaining.contains_key(c.instance.as_str()) {
                    rows.push(row(c));
                }
            }
        }
        let Some(window) = &self.admin else { return };
        window
            .global::<State>()
            .set_admin_rows(ModelRc::new(VecModel::from(rows)));
    }
    pub fn manage(&mut self, op: &str, key: &str) {
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        if !ui.get_can_manage() || ui.get_panel() != 6 {
            return;
        }
        match op {
            "edit" => {
                self.admin_serial = self.admin_serial.wrapping_add(1);
                if let Some((request, _)) = self.icon_upload.take() {
                    self.dispatch(Command::Media {
                        action: Box::new(rble_desktop::MediaAction::Cancel { request }),
                    });
                }
                ui.set_channel_icon_busy(false);
                ui.set_channel_icon("".into());
                self.channel = None;
                ui.set_managed(key.into());
                ui.set_channel_nick("".into());
                ui.set_channel_avatar("".into());
                ui.set_channel_description("".into());
                ui.set_channel_notice("".into());
                ui.set_channel_voice_only(false);
                self.dispatch(Command::ChannelProfile {
                    instance: key.into(),
                });
            }
            "save" => {
                let Some(c) = &self.channel else { return };
                if ui.get_managed() != c.instance.as_str() {
                    return;
                }
                if ui.get_channel_icon_busy() {
                    return;
                }
                let icon = ui.get_channel_icon().parse::<i64>().ok();
                let profile = chat::Profile {
                    icon_upload_id: (icon != c.icon_upload_id).then_some(icon.unwrap_or(0)),
                    revision: c.profile.revision,
                    nickname: ui.get_channel_nick().into(),
                    avatar: ui.get_channel_avatar().into(),
                    announcement: ui.get_channel_notice().into(),
                    description: ui.get_channel_description().into(),
                    mode: if c.profile.mode == chat::Mode::Forum {
                        chat::Mode::Forum
                    } else if ui.get_channel_voice_only() {
                        chat::Mode::VoiceOnly
                    } else {
                        chat::Mode::Mixed
                    },
                };
                self.dispatch(Command::ConfigureChannel {
                    instance: c.instance.clone(),
                    profile,
                });
            }
            "forum" => {
                self.dispatch(Command::CreateForum {
                    name: key.to_owned(),
                });
                ui.set_new_channel("".into());
            }
            "create" => {
                self.dispatch(Command::CreateChannel {
                    name: key.to_owned(),
                });
                ui.set_new_channel("".into());
            }
            "archive" => self.dispatch(Command::ArchiveChannel {
                instance: key.into(),
            }),
            _ => {
                let Some(dir) = self.directory.as_ref() else {
                    return;
                };
                let mut layout = dir.layout.clone();
                if !arrange(&mut layout, op, key) {
                    return;
                }
                if op == "section" {
                    ui.set_new_section("".into());
                }
                self.dispatch(Command::Layout { layout });
            }
        }
    }
}

fn arrange(layout: &mut chat::Layout, op: &str, key: &str) -> bool {
    let sections = &mut layout.sections;
    if op == "section" {
        if key.trim().is_empty() || key.trim().chars().count() > 48 || sections.len() >= 64 {
            return false;
        }
        sections.push(chat::Section {
            title: key.trim().into(),
            channels: vec![],
        });
        return true;
    }
    if key.is_empty() {
        return false;
    }
    if op == "default" && !key.starts_with("section-") {
        layout.default_channel =
            (layout.default_channel.as_deref() != Some(key)).then(|| key.into());
        return true;
    }
    if let Some(s) = key.strip_prefix("section-") {
        let Ok(i) = s.parse::<usize>() else {
            return false;
        };
        if i >= sections.len() {
            return false;
        }
        match op {
            "up" if i > 0 => sections.swap(i, i - 1),
            "down" if i + 1 < sections.len() => sections.swap(i, i + 1),
            "remove" => {
                sections.remove(i);
            }
            _ => return false,
        }
        return true;
    }
    let pos = sections
        .iter()
        .enumerate()
        .find_map(|(i, s)| s.channels.iter().position(|k| k == key).map(|j| (i, j)));
    let Some((i, j)) = pos else {
        if op == "up"
            && let Some(last) = sections.last_mut()
        {
            last.channels.push(key.into());
            return true;
        }
        return false;
    };
    match op {
        "up" if j > 0 => sections[i].channels.swap(j, j - 1),
        "down" if j + 1 < sections[i].channels.len() => sections[i].channels.swap(j, j + 1),
        "up" if i > 0 => {
            let channel = sections[i].channels.remove(j);
            sections[i - 1].channels.push(channel);
        }
        "down" => {
            let channel = sections[i].channels.remove(j);
            if let Some(next) = sections.get_mut(i + 1) {
                next.channels.insert(0, channel);
            }
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::arrange;
    use rble_desktop::chat::Layout;

    #[test]
    fn structural_sections_cannot_be_a_voice_default() {
        let mut layout = Layout::default();
        assert!(!arrange(&mut layout, "section", "   "));
        assert!(arrange(&mut layout, "section", "  语音开黑  "));
        assert_eq!(layout.sections[0].title, "语音开黑");
        let saved = layout.clone();
        for (op, key) in [
            ("default", "section-0"),
            ("default", ""),
            ("up", "section-typo"),
            ("remove", "section-1"),
            ("down", "section-0"),
            ("up", "section-0"),
        ] {
            assert!(!arrange(&mut layout, op, key));
            assert!(layout == saved);
        }
        assert!(arrange(&mut layout, "default", "main"));
        assert_eq!(layout.default_channel.as_deref(), Some("main"));
        assert!(arrange(&mut layout, "default", "main"));
        assert!(layout.default_channel.is_none());
    }

    #[test]
    fn reorder_across_sections_and_unsorted_without_losing_rooms() {
        let mut layout = Layout {
            revision: 17,
            ..Layout::default()
        };
        for title in ["游戏", "闲聊"] {
            assert!(arrange(&mut layout, "section", title));
        }
        for room in ["a", "b"] {
            assert!(arrange(&mut layout, "up", room));
        }
        assert!(arrange(&mut layout, "up", "b"));
        assert_eq!(layout.sections[1].channels, ["b", "a"]);
        assert!(arrange(&mut layout, "up", "b"));
        assert_eq!(layout.sections[0].channels, ["b"]);
        assert_eq!(layout.sections[1].channels, ["a"]);
        assert!(!arrange(&mut layout, "up", "b"));
        assert!(arrange(&mut layout, "default", "a"));
        assert!(arrange(&mut layout, "down", "b"));
        assert!(arrange(&mut layout, "down", "a"));
        assert_eq!(layout.sections[1].channels, ["b"]);
        assert!(arrange(&mut layout, "up", "section-1"));
        assert_eq!(layout.sections[0].title, "闲聊");
        assert!(arrange(&mut layout, "remove", "section-0"));
        assert!(layout.sections[0].channels.is_empty());
        assert_eq!(layout.default_channel.as_deref(), Some("a"));
        assert_eq!(layout.revision, 17);
    }
}
