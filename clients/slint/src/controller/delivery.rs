//! The two windows share one updater. All network, patch and verification
//! work runs on a short-lived thread independent of the voice runtime.
use super::{Controller, State, with_app};
use rble_desktop::{
    Lifecycle,
    updates::{self, Issue, Offer},
};
use slint::{ComponentHandle, Model, Timer, TimerMode};
use std::{
    path::{Path, PathBuf},
    time::Duration,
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
const PERIOD: Duration = Duration::from_secs(6 * 3600);
const RETRY: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
pub(super) struct Delivery {
    ready: Option<(Box<Offer>, PathBuf)>,
    busy: bool,
    last_check: Option<std::time::Instant>,
    check: Timer,
    pending: Timer,
}

type Result<T> = std::result::Result<T, Issue>;
enum Reply {
    Current,
    Saved(Box<Offer>, PathBuf),
    Verified(PathBuf),
}

fn launch(path: &Path) -> bool {
    #[cfg(windows)]
    let opened = std::process::Command::new(path)
        .args(["/S", "/RBLEAUTO"])
        .spawn();
    #[cfg(not(windows))]
    let opened = std::process::Command::new("/usr/bin/open")
        .arg(path)
        .spawn();
    opened.is_ok()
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
    let source = std::env::current_exe().ok();
    let path = rt.block_on(offer.download(&folder, source.as_deref(), |p| {
        let _ = slint::invoke_from_event_loop(move || {
            with_app(|c| c.deliver_status(&format!("正在下载更新 · {p}%")))
        });
    }))?;
    Ok(Reply::Saved(Box::new(offer), path))
}

impl Controller {
    pub(super) fn init_delivery(&self) {
        let what = format!("{VERSION} · {} {BUILD}", updates::channel_label());
        for ui in [self.window.global::<State>(), self.login.global::<State>()] {
            ui.set_build_label(what.as_str().into());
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
            self.start_delivery(false)
        }
    }
    fn schedule_check(&self, delay: Duration) {
        if AUTOMATIC {
            self.delivery.check.start(TimerMode::SingleShot, delay, || {
                with_app(|c| c.start_delivery(false))
            });
        }
    }
    pub(super) fn schedule_install(&self, seconds: u64) {
        if AUTOMATIC && cfg!(windows) && self.delivery.ready.is_some() && !self.delivery.busy {
            self.delivery.pending.start(
                TimerMode::SingleShot,
                Duration::from_secs(seconds),
                || with_app(|c| c.start_delivery(true)),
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
                    "退出并安装"
                } else {
                    "检查更新"
                }
                .into(),
            );
            ui.set_updating(self.delivery.busy);
            ui.set_update_note(text.into());
        }
    }
    fn install_blocker(&self) -> Option<&'static str> {
        let ui = self.window.global::<State>();
        let login = self.login.global::<State>();
        if self.desktop.voice_active() || ui.get_phase() != "offline" || ui.get_connected() {
            return Some("通话结束后即可安装。");
        }
        if login.get_busy()
            || self.login.global::<crate::Tester>().get_opened()
            || (self.account_id == 0 && login.get_login_editing())
        {
            return Some("请先完成登录或试音。");
        }
        if ui.get_uploading()
            || ui.get_avatar_busy()
            || ui.get_catalog_uploading()
            || ui.get_pending()
            || ui.get_forwarding()
            || ui.get_viewer()
            || ui.get_cache_busy()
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
            || ui.get_config_dirty()
            || ui.get_config_busy()
            || ui.get_catalog_busy()
            || ui.get_catalog_edit()
            || !ui.get_catalog_confirm().is_empty()
            || ui.get_release_busy()
            || ui.get_release_confirm()
            || ui.get_ext_ticket()
            || ui.get_ext_busy()
            || matches!(ui.get_panel(), 1 | 6 | 8 | 9 | 11)
        {
            return Some("请先处理草稿并退出编辑。");
        }
        None
    }
    pub fn delivery(&mut self) {
        self.start_delivery(self.delivery.ready.is_some());
    }
    fn start_delivery(&mut self, install: bool) {
        if self.delivery.busy {
            return;
        }
        let ready = if install {
            if self.delivery.ready.is_none() {
                return;
            }
            if let Some(reason) = self.install_blocker() {
                self.deliver_status(reason);
                self.schedule_install(30);
                return;
            }
            self.delivery.ready.clone()
        } else {
            None
        };
        if !install {
            self.delivery.last_check = Some(std::time::Instant::now());
        }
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
                    Some((offer, path)) => offer.verified(&path).map(|_| Reply::Verified(path)),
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
                "已是最新版本。"
            }
            Ok(Reply::Saved(offer, path)) => {
                self.desktop.lifecycle(Lifecycle::UpdateVerified);
                let text = format!("{} 已就绪", offer.name());
                self.delivery.ready = Some((offer, path));
                self.schedule_install(2);
                return self.deliver_status(&text);
            }
            Ok(Reply::Verified(path)) => {
                // A join request or new draft can race the disk rescan.
                if let Some(reason) = self.install_blocker() {
                    self.schedule_install(30);
                    return self.deliver_status(reason);
                }
                if launch(&path) {
                    self.delivery.busy = true;
                    self.delivery.check.stop();
                    let _ = slint::quit_event_loop();
                    return;
                }
                self.desktop.lifecycle(Lifecycle::UpdateFailed);
                "系统未能打开安装程序。"
            }
            Err(e) => {
                self.desktop.lifecycle(Lifecycle::UpdateFailed);
                if e != Issue::Network {
                    self.delivery.ready = None;
                } else {
                    self.schedule_install(30);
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
