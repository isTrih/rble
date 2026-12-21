//! The two windows share one updater. All network, patch and verification
//! work runs on a short-lived thread independent of the voice runtime.
use super::{Controller, State, with_app};
use rble_desktop::{
    Lifecycle, ReturnCall,
    updates::{self, Issue, Offer},
};
use slint::{ComponentHandle, Model, Timer, TimerMode};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const BUILD: &str = env!("RBLE_DESKTOP_BUILD");
const VERSION: &str = env!("CARGO_PKG_VERSION");
#[cfg(windows)]
const TARGET: &str = "windows-x64";
#[cfg(not(windows))]
const TARGET: &str = "macos-arm64";
const AUTOMATIC: bool = !cfg!(any(
    debug_assertions,
    feature = "preview",
    feature = "tray-test",
    test
));
const PERIOD: Duration = Duration::from_secs(30 * 60);
const INSTALL_GRACE: u64 = 30;
const RETRY: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
pub(super) struct Delivery {
    ready: Option<(Box<Offer>, PathBuf)>,
    busy: bool,
    relaunched: bool,
    returning: Option<ReturnCall>,
    joining: Option<ReturnCall>,
    wait_for_leave: Timer,
    waited: bool,
    prompt_on_ready: bool,
    last_check: Option<Instant>,
    announced: Option<u32>,
    snoozed: Option<Instant>,
    reminder: Timer,
    check: Timer,
    pending: Timer,
}

type Result<T> = std::result::Result<T, Issue>;
enum Reply {
    Current,
    Saved(Box<Offer>, PathBuf),
    Verified(PathBuf, u32, Option<ReturnCall>),
    HandoffFailed,
}

#[cfg(windows)]
fn launch(path: &Path, _build: u32, returning: bool) -> bool {
    let mut cmd = std::process::Command::new(path);
    cmd.args(["/S", "/RBLEAUTO"]);
    if returning {
        cmd.arg("/RBLEVOICE");
    }
    cmd.spawn().is_ok()
}

#[cfg(target_os = "macos")]
fn launch(path: &Path, build: u32, returning: bool) -> bool {
    // The signed, unprivileged helper waits for a matching installer receipt
    // and application signature. The system Installer retains its own consent.
    use std::{
        io::Read,
        process::{Command, Stdio},
    };
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Ok(mut observer) = Command::new(exe.with_file_name("RbleMedia"))
        .arg(if returning {
            "--reopen-call"
        } else {
            "--reopen"
        })
        .arg(build.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let mut ready = [0];
    if observer
        .stdout
        .take()
        .is_some_and(|mut out| out.read_exact(&mut ready).is_ok())
        && ready == [1]
        && Command::new("/usr/bin/open")
            .arg(path)
            .status()
            .is_ok_and(|s| s.success())
    {
        true
    } else {
        let _ = observer.kill();
        let _ = observer.wait();
        false
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn launch(_: &Path, _: u32, _: bool) -> bool {
    false
}

#[derive(Clone, Copy, PartialEq)]
enum Request {
    Check,
    Idle,
    Install,
}

fn check_and_download() -> Result<Reply> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let current = BUILD.parse().map_err(|_| Issue::Invalid)?;
    let folder = crate::configuration()?.directory.join("Updates");
    let Some(offer) = rt.block_on(updates::check(TARGET, VERSION, current, &folder))? else {
        return Ok(Reply::Current);
    };
    let (build, label) = (offer.build(), offer.name().to_owned());
    let _ = slint::invoke_from_event_loop(move || with_app(|c| c.offer_available(build, &label)));
    let source = std::env::current_exe().ok();
    let path = rt.block_on(offer.download(&folder, source.as_deref(), |p| {
        let _ = slint::invoke_from_event_loop(move || {
            with_app(|c| {
                for ui in [c.window.global::<State>(), c.login.global::<State>()] {
                    ui.set_update_progress(i32::from(p));
                }
                c.deliver_status(&format!("正在下载更新 · {p}%"));
            })
        });
    }))?;
    Ok(Reply::Saved(Box::new(offer), path))
}

impl Controller {
    pub(super) fn init_delivery(&mut self) {
        self.delivery.relaunched = std::env::args_os()
            .nth(1)
            .is_some_and(|a| a == "--after-update-call");
        let what = format!("{VERSION} · {} {BUILD}", updates::channel_label());
        for ui in [self.window.global::<State>(), self.login.global::<State>()] {
            ui.set_build_label(what.as_str().into());
            ui.set_update_automatic(cfg!(windows));
        }
        self.schedule_check(Duration::from_secs(12));
    }
    // A server event can only advance our normal check. Cap how often even
    // a compromised community can make clients contact the official origin.
    pub(super) fn release_changed(&mut self) {
        if AUTOMATIC
            && !self.delivery.busy
            && self
                .delivery
                .last_check
                .is_none_or(|last| last.elapsed() >= RETRY)
        {
            self.start_delivery(Request::Check)
        }
    }
    fn schedule_check(&self, delay: Duration) {
        if AUTOMATIC {
            self.delivery.check.start(TimerMode::SingleShot, delay, || {
                with_app(|c| c.start_delivery(Request::Check))
            });
        }
    }
    fn offer_available(&mut self, build: u32, label: &str) {
        let fresh = self.delivery.announced.replace(build) != Some(build);
        if fresh {
            self.delivery.snoozed = None;
            self.delivery.reminder.stop();
            self.delivery.ready = None;
            self.delivery.prompt_on_ready = true;
        }
        for ui in [self.window.global::<State>(), self.login.global::<State>()] {
            ui.set_update_version(label.into());
            if fresh {
                ui.set_update_open(true);
            }
        }
        self.deliver_status("正在准备更新…");
    }

    pub fn defer_update(&mut self) {
        if self.delivery.busy && self.delivery.ready.is_some() {
            return;
        }
        for ui in [self.window.global::<State>(), self.login.global::<State>()] {
            ui.set_update_open(false);
        }
        if self.delivery.ready.is_none() {
            return;
        }
        self.delivery.pending.stop();
        self.delivery.snoozed = Some(Instant::now() + PERIOD);
        self.delivery
            .reminder
            .start(TimerMode::SingleShot, PERIOD, || {
                with_app(|c| {
                    c.delivery.snoozed = None;
                    if c.delivery.ready.is_some() {
                        for ui in [c.window.global::<State>(), c.login.global::<State>()] {
                            ui.set_update_open(true);
                        }
                        c.schedule_install();
                    }
                })
            });
    }

    fn schedule_install(&self) {
        if self
            .delivery
            .snoozed
            .is_some_and(|until| Instant::now() < until)
        {
            return;
        }
        if AUTOMATIC
            && cfg!(windows)
            && self.delivery.ready.is_some()
            && !self.delivery.busy
            && !self.desktop.voice_active()
        {
            self.delivery.pending.start(
                TimerMode::SingleShot,
                Duration::from_secs(INSTALL_GRACE),
                || with_app(|c| c.start_delivery(Request::Idle)),
            );
        }
    }
    fn deliver_status(&self, text: &str) {
        let ready = self.delivery.ready.is_some();
        for ui in [self.window.global::<State>(), self.login.global::<State>()] {
            ui.set_update_ready(ready);
            ui.set_update_required(
                self.delivery
                    .ready
                    .as_ref()
                    .is_some_and(|(offer, _)| offer.required()),
            );
            ui.set_update_label(
                if ready {
                    "立即安装"
                } else {
                    "检查更新"
                }
                .into(),
            );
            ui.set_updating(self.delivery.busy);
            if !self.delivery.busy {
                ui.set_update_progress(-1);
                if !ready {
                    ui.set_update_version("".into());
                }
            }
            ui.set_update_note(text.into());
        }
    }
    fn install_blocker(&self, allow_call: bool) -> Option<&'static str> {
        let ui = self.window.global::<State>();
        let login = self.login.global::<State>();
        if !allow_call
            && (self.desktop.voice_active() || ui.get_phase() != "offline" || ui.get_connected())
        {
            return Some("语音中，自动安装已暂停。");
        }
        if ui.get_playing() {
            return Some("退出游戏模式后即可安装。");
        }
        if login.get_busy()
            || self.login.global::<crate::Tester>().get_opened()
            || (self.account_id == 0 && login.get_login_editing())
        {
            return Some("请先完成登录或试音。");
        }
        if ui.get_uploading()
            || ui.get_avatar_busy()
            || ui.get_pending()
            || ui.get_applying()
            || ui.get_fitting_dirty()
            || ui.get_forwarding()
            || ui.get_viewer()
            || ui.get_cache_busy()
            || ui.get_folder_busy()
            || !ui.get_file_status().is_empty()
            || !ui.get_file_delete().is_empty()
            || ui.get_files().row_count() > 0
            || self.pending.is_some()
        {
            return Some("请先完成文件或消息操作。");
        }
        if !ui.get_draft().is_empty()
            || !ui.get_editing().is_empty()
            || !ui.get_topic_title().is_empty()
            || !ui.get_topic_tags().is_empty()
            || ui.get_composing()
            || self.inbox.has_drafts()
            || ui.get_new_chat()
            || self.admin.is_some()
            || ui.get_panel() == 1
        {
            return Some("请先处理草稿并退出编辑。");
        }
        None
    }

    fn call_snapshot(&self, build: u32) -> Option<ReturnCall> {
        let ui = self.window.global::<State>();
        if !self.desktop.voice_active() || !ui.get_connected() || ui.get_phase() != "connected" {
            return None;
        }
        ReturnCall::capture(
            self.room.as_deref()?,
            &ui.get_host(),
            self.account_id,
            build,
            ui.get_muted(),
            ui.get_deaf(),
        )
    }

    // Consume the OS-protected handoff only on the installer-launched process.
    // The user's normal session policy still governs authentication.
    pub(super) fn after_login(&mut self, resumable: bool, restored: bool) {
        let ui = self.window.global::<State>();
        ui.set_update_remembered(resumable);
        if !std::mem::take(&mut self.delivery.relaunched) {
            return;
        }
        if let Some(mut call) = BUILD.parse().ok().and_then(ReturnCall::consume)
            && call.matches_user(&ui.get_host(), self.account_id)
        {
            if !restored {
                call.muted = true;
            }
            self.delivery.returning = Some(call);
            self.delivery.waited = false;
        }
    }

    pub(super) fn after_directory(&mut self) {
        let Some(call) = self.delivery.returning.take() else {
            return;
        };
        // A member may already have selected a room while reconnecting.
        if self.desktop.voice_active() {
            return;
        }
        // On fast restarts the old connection may still be expiring. Wait for a
        // roster event or one fresh directory read before giving up. Never
        // displace a user who moved the call to another device in the meantime.
        if !self.delivery.waited
            && self
                .inbox
                .places
                .iter()
                .any(|p| p.preview.members.iter().any(|m| m.id == self.account_id))
        {
            self.delivery.returning = Some(call);
            if !self.delivery.wait_for_leave.running() {
                self.delivery.wait_for_leave.start(
                    TimerMode::SingleShot,
                    Duration::from_secs(12),
                    || {
                        with_app(|c| {
                            if c.delivery.returning.is_some() {
                                c.delivery.waited = true;
                                c.dispatch(super::Command::RefreshCommunity);
                            }
                        })
                    },
                );
            }
            return;
        }
        self.delivery.wait_for_leave.stop();
        let Some(channel) = call.target(&self.inbox.places) else {
            self.update_error("已更新，原语音频道暂时无法自动加入，请手动选择。");
            return;
        };
        let ui = self.window.global::<State>();
        ui.set_muted(true);
        ui.set_deaf(call.deaf);
        self.configure();
        if self.desktop.dispatch(super::Command::Join {
            channel: Some(channel),
        }) {
            self.delivery.joining = Some(call);
            self.browse(channel as i32, None);
        }
    }

    pub(super) fn after_voice(&mut self, phase: &str) {
        if phase == "offline" {
            self.delivery.joining = None;
            self.schedule_install();
            return;
        }
        if phase != "connected" {
            return;
        }
        let Some(call) = self.delivery.joining.take() else {
            return;
        };
        let ui = self.window.global::<State>();
        if !call.matches_user(&ui.get_host(), self.account_id)
            || !self.room.as_deref().is_some_and(|room| call.arrived(room))
        {
            self.dispatch(super::Command::Leave);
            self.update_error("原语音频道已变更，已停止自动加入。");
        } else if call.fresh_for_mic() && ui.get_muted() {
            // Run the same OS permission gate as a user pressing the mic button.
            self.action("mute");
        }
    }

    pub(crate) fn cancel_return(&mut self) {
        self.delivery.wait_for_leave.stop();
        self.delivery.joining = None;
        self.delivery.returning = None;
    }

    #[cfg(feature = "preview")]
    pub(crate) fn test_handoff(&self) -> ReturnCall {
        assert!(self.install_blocker(false).is_some());
        self.call_snapshot(BUILD.parse().unwrap())
            .expect("active voice snapshot")
    }

    #[cfg(feature = "preview")]
    pub(crate) fn test_restore(&mut self, call: ReturnCall) {
        assert!(call.matches_user(&self.window.global::<State>().get_host(), self.account_id));
        self.delivery.returning = Some(call);
        self.dispatch(super::Command::RefreshCommunity);
    }

    pub fn delivery(&mut self) {
        if self.delivery.busy {
            return;
        }
        self.delivery.snoozed = None;
        self.delivery.reminder.stop();
        self.start_delivery(if self.delivery.ready.is_some() {
            Request::Install
        } else {
            Request::Check
        });
    }
    fn start_delivery(&mut self, request: Request) {
        if self.delivery.busy {
            return;
        }
        let install = request != Request::Check;
        let mut call = None;
        let ready = if install {
            let Some((offer, path)) = self.delivery.ready.as_ref() else {
                return;
            };
            if request == Request::Install {
                call = self.call_snapshot(offer.build());
            }
            if let Some(reason) = self.install_blocker(call.is_some()) {
                self.deliver_status(reason);
                self.schedule_install();
                return;
            }
            Some((offer.clone(), path.clone()))
        } else {
            self.delivery.last_check = Some(Instant::now());
            None
        };
        self.delivery.pending.stop();
        self.delivery.check.stop();
        self.delivery.busy = true;
        self.desktop.lifecycle(Lifecycle::UpdateStarted);
        self.deliver_status(if install {
            "正在验证安装包…"
        } else {
            "正在检查更新…"
        });
        let job = std::thread::Builder::new()
            .name("rble-update".into())
            .spawn(move || {
                let result = match ready {
                    Some((offer, path)) => offer.verified(&path).map(|_| {
                        if call.as_ref().is_some_and(|c| !c.save()) {
                            return Reply::HandoffFailed;
                        }
                        Reply::Verified(path, offer.build(), call)
                    }),
                    None => check_and_download(),
                };
                let _ = slint::invoke_from_event_loop(move || with_app(|c| c.delivered(result)));
            });
        if job.is_err() {
            self.delivered(Err(Issue::Storage));
        }
    }
    fn delivered(&mut self, result: Result<Reply>) {
        self.delivery.busy = false;
        self.schedule_check(if result.is_err() { RETRY } else { PERIOD });
        let message = match result {
            Ok(Reply::Current) => {
                self.delivery.ready = None;
                self.delivery.announced = None;
                self.delivery.reminder.stop();
                "已是最新版本。"
            }
            Ok(Reply::Saved(offer, path)) => {
                self.desktop.lifecycle(Lifecycle::UpdateVerified);
                let text = self.install_blocker(true).unwrap_or("下载和校验已完成。");
                if std::mem::take(&mut self.delivery.prompt_on_ready) {
                    for ui in [self.window.global::<State>(), self.login.global::<State>()] {
                        ui.set_update_open(true);
                    }
                }
                self.delivery.ready = Some((offer, path));
                self.schedule_install();
                return self.deliver_status(text);
            }
            Ok(Reply::HandoffFailed) => {
                self.desktop.lifecycle(Lifecycle::UpdateFailed);
                "无法保存返回频道的状态，语音保持连接。"
            }
            Ok(Reply::Verified(path, build, call)) => {
                // Recheck edits and the exact call after the worker's disk rescan.
                let ui = self.window.global::<State>();
                let changed = call.as_ref().is_some_and(|c| {
                    !c.matches_user(&ui.get_host(), self.account_id)
                        || !self.room.as_ref().is_some_and(|r| c.arrived(r))
                        || !self.desktop.voice_active()
                        || !ui.get_connected()
                        || c.muted != ui.get_muted()
                        || c.deaf != ui.get_deaf()
                });
                if let Some(reason) = self
                    .install_blocker(call.is_some())
                    .or(changed.then_some("通话状态已变化，请重新确认安装。"))
                {
                    if call.is_some() {
                        ReturnCall::clear();
                    }
                    self.schedule_install();
                    return self.deliver_status(reason);
                }
                if launch(&path, build, call.is_some()) {
                    // Once the installer is running, suspend capture immediately.
                    if call.is_some() {
                        self.dispatch(super::Command::Leave);
                    }
                    self.delivery.busy = true;
                    self.delivery.check.stop();
                    let _ = slint::quit_event_loop();
                    return;
                }
                if call.is_some() {
                    ReturnCall::clear();
                }
                self.desktop.lifecycle(Lifecycle::UpdateFailed);
                "系统未能打开安装程序。"
            }
            Err(e) => {
                self.desktop.lifecycle(Lifecycle::UpdateFailed);
                if e != Issue::Network {
                    self.delivery.ready = None;
                    self.delivery.announced = None;
                    self.delivery.reminder.stop();
                } else {
                    self.schedule_install();
                }
                match e {
                    Issue::Network => "网络连接失败，请稍后重试。",
                    Issue::Storage => "无法读写更新目录，请检查磁盘空间。",
                    Issue::Stale => "版本信息已过期，请检查系统时间。",
                    Issue::Invalid => "更新验证失败，已保留当前版本。",
                }
            }
        };
        self.deliver_status(message);
    }
}
