use super::{Controller, ListRow, State, view, with_app};
use rble_desktop::{
    Command, FileAction, FileEvent,
    storage::{FilePage, MAX_FILE_BYTES, Phase, safe_file_name},
};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct Library {
    seq: u32,
    listing: Option<u32>,
    key: Option<String>,
    pages: Vec<i64>,
    page: Option<Box<FilePage>>,
    working: Option<Job>,
}
struct Job {
    request: u32,
    instance: String,
    success: &'static str,
}

pub(crate) fn size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1 << 20 {
        format!("{:.1} KiB", bytes as f64 / 1024.)
    } else if bytes < 1 << 30 {
        format!("{:.1} MiB", bytes as f64 / 1048576.)
    } else {
        format!("{:.2} GiB", bytes as f64 / 1073741824.)
    }
}
impl Library {
    fn next(&mut self) -> u32 {
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }
    fn clear(&mut self, ui: &State) {
        self.page = None;
        ui.set_library_rows(ModelRc::default());
        ui.set_folder_upload(false);
        ui.set_file_delete("".into());
        ui.set_folder_next(false);
        ui.set_folder_prev(false);
        ui.set_folder_name("".into());
    }
    fn render(&self, ui: &State, page: &FilePage) {
        let rows = if let Some(dir) = &page.current {
            ui.set_folder_name(dir.name.as_str().into());
            ui.set_folder_upload(dir.can_upload);
            ui.set_folder_prev(!self.pages.is_empty());
            ui.set_folder_next(page.before.is_some());
            page.files
                .iter()
                .map(|f| ListRow {
                    key: f.id.to_string().into(),
                    title: f.name.as_str().into(),
                    subtitle: format!(
                        "{} · {} · {}",
                        size(f.bytes),
                        f.uploader,
                        view::stamp(f.created_at)
                    )
                    .into(),
                    badge: f.can_delete,
                    active: false,
                    ..Default::default()
                })
                .collect::<Vec<_>>()
        } else {
            page.folders
                .iter()
                .map(|folder| ListRow {
                    key: folder.instance.as_str().into(),
                    title: folder.name.as_str().into(),
                    subtitle: format!("{} 个文件", folder.count).into(),
                    badge: false,
                    active: true,
                    ..Default::default()
                })
                .collect()
        };
        ui.set_library_rows(ModelRc::new(VecModel::from(rows)));
    }
}

pub fn action(op: SharedString, key: SharedString) {
    // Release the controller borrow before a native picker runs its event loop.
    if matches!(op.as_str(), "upload" | "save") {
        #[cfg(any(windows, target_os = "macos"))]
        {
            let mut context = None;
            with_app(|c| {
                let Some(page) = &c.library.page else { return };
                let Some(dir) = &page.current else { return };
                let name = if op == "save" {
                    let Some(item) = page.files.iter().find(|f| f.id.to_string() == key.as_str())
                    else {
                        return;
                    };
                    Some(item.name.clone())
                } else {
                    None
                };
                context = Some((c.account_id, dir.instance.clone(), name))
            });
            let Some((user, folder, name)) = context else {
                return;
            };
            let dialog = rfd::FileDialog::new();
            let path = if let Some(name) = name {
                dialog.set_file_name(&name).save_file()
            } else {
                dialog.pick_file()
            };
            if let Some(path) = path {
                with_app(|c| {
                    if c.account_id == user && c.library.key.as_ref() == Some(&folder) {
                        c.library_action(&op, &key, Some(path))
                    }
                })
            }
        }
        return;
    }
    with_app(|c| c.library_action(&op, &key, None))
}

impl Controller {
    fn library_list(&mut self) {
        let ui = self.window.global::<State>();
        self.library.clear(&ui);
        let request = self.library.next();
        let action = FileAction::List {
            instance: self.library.key.clone(),
            before: self.library.pages.last().copied(),
        };
        let queued = self.desktop.dispatch(Command::Files {
            request,
            action: Box::new(action),
        });
        self.library.listing = queued.then_some(request);
        ui.set_folder_busy(queued);
        if !queued {
            self.update_error("暂时无法读取文件目录。")
        }
    }

    pub(crate) fn library_action(&mut self, op: &str, key: &str, path: Option<PathBuf>) {
        if op == "cancel" {
            if let Some(job) = &self.library.working {
                self.dispatch(Command::Files {
                    request: job.request,
                    action: Box::new(FileAction::Cancel),
                });
            }
            return;
        }
        if matches!(op, "root" | "here" | "progress" | "folder") {
            self.library.key = match op {
                "root" => None,
                "here" => self
                    .selected_place()
                    .filter(|p| p.preview.can_browse && p.mode != rble_desktop::chat::Mode::Direct)
                    .map(|p| p.instance.clone()),
                "progress" => self.library.working.as_ref().map(|w| w.instance.clone()),
                _ => Some(key.into()),
            };
            self.open(7, None);
            self.library.pages.clear();
            self.library_list();
            return;
        }
        if self.window.global::<State>().get_panel() != 7 {
            return;
        }
        if matches!(op, "next" | "prev" | "refresh") {
            if op == "next"
                && let Some(cursor) = self.library.page.as_ref().and_then(|p| p.before)
            {
                self.library.pages.push(cursor);
            }
            if op == "prev" {
                self.library.pages.pop();
            }
            self.library_list();
            return;
        }
        let Some(page) = &self.library.page else {
            return;
        };
        let Some(dir) = &page.current else { return };
        if self.library.working.is_some() {
            return;
        }
        let instance = dir.instance.clone();
        let (action, label, message) = if op == "upload" && dir.can_upload {
            let Some(path) = path else { return };
            let Some(name) = path
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| safe_file_name(s))
                .map(String::from)
            else {
                self.update_error("文件名过长或包含无效字符。");
                return;
            };
            if !std::fs::metadata(&path)
                .is_ok_and(|m| m.is_file() && (1..=MAX_FILE_BYTES).contains(&m.len()))
            {
                self.update_error("请选择 1 字节至 256 MiB 的普通文件。");
                return;
            }
            (
                FileAction::Upload {
                    instance: instance.clone(),
                    name: name.clone(),
                    path,
                },
                name,
                "已上传到频道文件。",
            )
        } else {
            let Some(file) = page.files.iter().find(|f| f.id.to_string() == key) else {
                return;
            };
            let id = file.id;
            if op == "remove"
                && file.can_delete
                && self.window.global::<State>().get_file_delete() == key
            {
                (
                    FileAction::Remove {
                        instance: instance.clone(),
                        id,
                    },
                    file.name.clone(),
                    "文件已移除。",
                )
            } else if op == "save"
                && let Some(path) = path
            {
                if path.exists() {
                    self.update_error("该文件名已存在，请另选保存位置或文件名。");
                    return;
                }
                (
                    FileAction::Download {
                        instance: instance.clone(),
                        id,
                        path,
                    },
                    file.name.clone(),
                    "文件已保存。",
                )
            } else {
                return;
            }
        };
        let request = self.library.next();
        if !self.desktop.dispatch(Command::Files {
            request,
            action: Box::new(action),
        }) {
            self.update_error("文件任务暂时不可用。");
            return;
        }
        self.library.working = Some(Job {
            request,
            instance,
            success: message,
        });
        let ui = self.window.global::<State>();
        ui.set_file_progress(0);
        ui.set_file_delete("".into());
        ui.set_file_label(label.into());
        ui.set_file_status(
            if op == "remove" {
                "正在移除"
            } else {
                "准备文件"
            }
            .into(),
        );
        ui.set_file_cancellable(op != "remove");
    }
    pub(super) fn library_update(&mut self, event: FileEvent) {
        let ui = self.window.global::<State>();
        match event {
            FileEvent::Listed { request, page } if self.library.listing == Some(request) => {
                ui.set_folder_busy(false);
                self.library.listing = None;
                if let Some(p) = &page {
                    self.library.render(&ui, p);
                }
                self.library.page = page;
            }
            FileEvent::Progress { request, state }
                if self
                    .library
                    .working
                    .as_ref()
                    .is_some_and(|w| w.request == request) =>
            {
                let percent = state
                    .done
                    .saturating_mul(100)
                    .checked_div(state.total)
                    .unwrap_or(0)
                    .min(100);
                ui.set_file_progress(percent as i32);
                ui.set_file_cancellable(state.phase != Phase::Confirming);
                ui.set_file_status(match state.phase {
                    Phase::Preparing => "准备文件".into(),
                    Phase::Transferring => format!("传输中 {percent}%").into(),
                    Phase::Confirming => "正在确认".into(),
                });
            }
            FileEvent::Finished {
                request,
                success,
                cancelled,
            } if self
                .library
                .working
                .as_ref()
                .is_some_and(|w| w.request == request) =>
            {
                let job = self.library.working.take().unwrap();
                ui.set_file_status("".into());
                ui.set_file_label("".into());
                if success || cancelled {
                    ui.set_error(false);
                    ui.set_message(
                        if cancelled {
                            "传输已取消。"
                        } else {
                            job.success
                        }
                        .into(),
                    );
                }
                if success && ui.get_panel() == 7 {
                    self.library.pages.clear();
                    self.library_list();
                }
            }
            FileEvent::Changed { channel }
                if ui.get_panel() == 7
                    && self.library.working.is_none()
                    && self.library.page.as_ref().is_some_and(|p| {
                        p.current.as_ref().is_none_or(|f| f.channel == channel)
                    }) =>
            {
                self.library_list()
            }
            _ => {}
        }
    }
}
