//! Manual updates share a single state across the signed-out and signed-in
//! windows. Networking and file verification never run on the audio executor.
use super::{Controller, State, with_app};
use rble_desktop::updates::{self, Issue, Offer};
use slint::{ComponentHandle, Model};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const BUILD: &str = env!("RBLE_DESKTOP_BUILD");
const VERSION: &str = env!("CARGO_PKG_VERSION");
#[cfg(windows)]
const TARGET: &str = "windows-x64";
#[cfg(not(windows))]
const TARGET: &str = "macos-arm64";

#[derive(Default)]
pub(super) struct Delivery {
    available: Option<Offer>,
    ready: Option<PathBuf>,
    cancel: Arc<AtomicBool>,
    busy: bool,
}

enum Reply {
    Checked(Option<Offer>),
    Saved(PathBuf),
    Verified(PathBuf),
}
type Result<T> = std::result::Result<T, Issue>;
fn launch(path: &Path) -> bool {
    #[cfg(windows)]
    let opened = std::process::Command::new(path).spawn();
    #[cfg(not(windows))]
    let opened = std::process::Command::new("/usr/bin/open")
        .arg(path)
        .spawn();
    opened.is_ok()
}

impl Controller {
    pub(super) fn init_delivery(&self) {
        let what = format!("{VERSION} · 预览版 {BUILD}");
        for ui in [self.window.global::<State>(), self.login.global::<State>()] {
            ui.set_build_label(what.as_str().into());
        }
    }
    fn deliver_status(&self, text: &str) {
        let label = match (&self.delivery.ready, &self.delivery.available) {
            (Some(_), _) => "退出并安装",
            (None, Some(_)) => "下载更新",
            _ => "检查更新",
        };
        for ui in [self.window.global::<State>(), self.login.global::<State>()] {
            ui.set_update_label(label.into());
            ui.set_updating(self.delivery.busy);
            ui.set_update_note(text.into());
        }
    }
    pub(super) fn interrupt_delivery(&self) {
        self.delivery.cancel.store(true, Ordering::Release);
    }
    fn in_call(&self) -> bool {
        self.window.global::<State>().get_phase() != "offline"
    }
    // Recheck after hashing too. The user may start a file transfer, switch
    // channels or type another draft while verification is running.
    fn has_unsaved_work(&self) -> bool {
        let ui = self.window.global::<State>();
        ui.get_uploading()
            || ui.get_avatar_busy()
            || ui.get_pending()
            || ui.get_forwarding()
            || !ui.get_file_status().is_empty()
            || !ui.get_draft().is_empty()
            || !ui.get_topic_title().is_empty()
            || !ui.get_topic_tags().is_empty()
            || ui.get_files().row_count() > 0
            || self.inbox.has_drafts()
    }
    pub fn delivery(&mut self) {
        if self.delivery.busy {
            return;
        }
        let offer = self.delivery.available.clone();
        let path = self.delivery.ready.clone();
        if offer.is_some() && self.in_call() {
            self.deliver_status("请先结束通话，避免影响语音。");
            return;
        }
        if path.is_some() && self.has_unsaved_work() {
            self.deliver_status("请先处理各频道草稿和文件任务。");
            return;
        }
        let folder = crate::configuration().map(|cfg| cfg.directory.join("Updates"));
        self.delivery.busy = true;
        self.delivery.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.delivery.cancel.clone();
        self.deliver_status(if path.is_some() {
            "正在验证安装包…"
        } else if offer.is_some() {
            "正在下载更新…"
        } else {
            "正在检查更新…"
        });
        let job = std::thread::Builder::new()
            .name("rble-update".into())
            .spawn(move || {
                let run = || -> Result<Reply> {
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?;
                    let Some(offer) = offer else {
                        return rt
                            .block_on(updates::check(TARGET, VERSION, BUILD.parse().unwrap()))
                            .map(Reply::Checked);
                    };
                    if let Some(path) = path {
                        offer.verified(&path)?;
                        return Ok(Reply::Verified(path));
                    }
                    rt.block_on(offer.download(&folder?, &cancel, |p| {
                        let _ = slint::invoke_from_event_loop(move || {
                            with_app(|c| c.deliver_status(&format!("正在下载更新 · {p}%")))
                        });
                    }))
                    .map(Reply::Saved)
                };
                let result = run();
                let _ = slint::invoke_from_event_loop(move || with_app(|c| c.delivered(result)));
            });
        if job.is_err() {
            self.delivered(Err(Issue::Storage))
        }
    }
    fn delivered(&mut self, result: Result<Reply>) {
        self.delivery.busy = false;
        let message = match result {
            Ok(Reply::Checked(Some(offer))) => {
                let text = format!("发现新版本 {}", offer.name());
                self.delivery.available = Some(offer);
                return self.deliver_status(&text);
            }
            Ok(Reply::Checked(None)) => "已是最新版本。",
            Ok(Reply::Saved(path)) => {
                self.delivery.ready = Some(path);
                "安装包已验证，安装将退出 Rble。"
            }
            Ok(Reply::Verified(_))
                if self.in_call() || self.delivery.cancel.load(Ordering::Acquire) =>
            {
                "请先结束通话，再安装更新。"
            }
            Ok(Reply::Verified(_)) if self.has_unsaved_work() => "请先处理各频道草稿和文件任务。",
            Ok(Reply::Verified(path)) => {
                if launch(&path) {
                    let _ = slint::quit_event_loop();
                    return;
                }
                "系统未能打开安装程序。"
            }
            Err(Issue::Storage) => "无法读写更新目录，请检查磁盘空间。",
            Err(Issue::Network) => "网络连接失败，请稍后重试。",
            Err(Issue::InCall) => "为保证通话质量，下载已停止。",
            Err(e) => {
                self.delivery = Delivery::default();
                if e == Issue::Stale {
                    "版本信息已过期，请检查系统时间。"
                } else {
                    "更新验证失败，已保留当前版本。"
                }
            }
        };
        self.deliver_status(message);
    }
}
