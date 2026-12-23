//! Allow-listed local diagnostics. Producers never format or wait for disk.
//! There is no path from a raw command, notice, server body or token to a log.
use super::{ChatAction, Command, Diagnostics, Emit, MediaAction, MediaEvent, Update};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::mpsc::{SyncSender, sync_channel},
    time::{SystemTime, UNIX_EPOCH},
};
const LIMIT: u64 = 512 * 1024;
const LOG: &str = "current.jsonl";
const PREVIOUS: &str = "previous.jsonl";
const EXPORT: &str = "Rble-debug.jsonl";

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DebugAction {
    Status,
    Enable,
    Disable,
    Clear,
    Export,
}

#[derive(Serialize, Clone, Copy, Debug)]
pub struct Memory {
    pub working_kib: usize,
    pub peak_kib: usize,
    pub private_commit_kib: usize,
    pub private_working_kib: Option<usize>,
}
#[cfg(windows)]
pub fn memory() -> Option<Memory> {
    use windows_sys::Win32::System::{
        ProcessStatus::{
            K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX, PROCESS_MEMORY_COUNTERS_EX2,
        },
        Threading::GetCurrentProcess,
    };
    let mut m = PROCESS_MEMORY_COUNTERS_EX2::default();
    for bytes in [
        size_of::<PROCESS_MEMORY_COUNTERS_EX2>(),
        size_of::<PROCESS_MEMORY_COUNTERS_EX>(),
    ] {
        m.cb = bytes as u32;
        // SAFETY: the extended structure has both documented prefixes. The
        // current-process pseudo-handle has no ownership or cleanup requirement.
        if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut m).cast(), m.cb) } != 0 {
            return Some(Memory {
                working_kib: m.WorkingSetSize / 1024,
                peak_kib: m.PeakWorkingSetSize / 1024,
                private_commit_kib: m.PrivateUsage / 1024,
                // Some Windows builds accept the larger buffer but write only
                // the EX prefix. Do not report an untouched zero as real usage.
                private_working_kib: (bytes == size_of::<PROCESS_MEMORY_COUNTERS_EX2>()
                    && m.cb as usize == bytes
                    && (1024..=m.WorkingSetSize).contains(&m.PrivateWorkingSetSize))
                .then_some(m.PrivateWorkingSetSize / 1024),
            });
        }
    }
    None
}
#[cfg(not(windows))]
pub fn memory() -> Option<Memory> {
    None
}

#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum Record {
    Start {
        os: &'static str,
        arch: &'static str,
        version: &'static str,
    },
    State {
        kind: &'static str,
    },
    Appearance {
        revision: i64,
        resource_revision: u64,
        background: bool,
        animation: bool,
    },
    Voice {
        phase: &'static str,
        udp: Option<bool>,
        peers: usize,
    },
    Network {
        sample: Diagnostics,
    },
    Audio {
        input_error: bool,
        output_error: bool,
    },
    Tuning {
        target_kbps: u32,
        low_cut: bool,
        listen_low_cut: bool,
    },
    Settings {
        mute: bool,
        deaf: bool,
        ptt: bool,
        noise: bool,
        echo: bool,
        target_kbps: u32,
        low_cut: bool,
        listen_low_cut: bool,
    },
}

enum Work {
    Record(Record),
    Action(DebugAction),
}
#[derive(Clone, Default)]
pub(super) struct Trace(Option<SyncSender<Work>>);
impl Trace {
    pub fn start(root: &Path, sink: Emit) -> Self {
        let path = root.join("diagnostics");
        let (tx, rx) = sync_channel(128);
        let thread = std::thread::Builder::new()
            .name("rble-debug".into())
            .spawn(move || {
                let mut writer = Writer::new(path);
                for item in rx {
                    match item {
                        Work::Record(row) if writer.enabled => {
                            let _ = writer.append(row);
                        }
                        Work::Record(_) => (),
                        Work::Action(action) => match writer.apply(action) {
                            Ok(path) => sink(Update::Debug {
                                action,
                                enabled: writer.enabled,
                                path,
                            }),
                            Err(_) => sink(Update::Failure {
                                message: "无法处理本机诊断记录，请检查可用空间。",
                            }),
                        },
                    }
                }
            });
        let trace = Self(thread.ok().map(|_| tx));
        trace.log(Record::Start {
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            version: env!("CARGO_PKG_VERSION"),
        });
        trace
    }
    fn push(&self, item: Work) -> bool {
        self.0.as_ref().is_some_and(|tx| tx.try_send(item).is_ok())
    }
    fn log(&self, row: Record) {
        self.push(Work::Record(row));
    }
    pub fn action(&self, action: DebugAction) -> bool {
        self.push(Work::Action(action))
    }
    pub fn sample(&self, sample: Diagnostics) {
        self.log(Record::Network { sample });
    }
    pub fn state(&self, kind: &'static str) {
        self.log(Record::State { kind });
    }
    pub fn command(&self, cmd: &Command) {
        self.state(match cmd {
            Command::Login { .. } => "login",
            Command::Resume { .. } => "resume",
            Command::Logout => "logout",
            Command::CheckConnection { .. } => "check_connection",
            Command::CheckSound { .. } => "check_sound",
            Command::Join { .. } => "join",
            Command::Leave => "leave",
            Command::WakeVoice => "foreground",
            Command::PrepareAudio => "route_pending",
            Command::ReopenAudio => "route",
            Command::Tunnel { enabled: true } => "force_tcp",
            Command::Tunnel { .. } => "auto_udp",
            Command::Tune { tuning } => {
                return self.log(Record::Tuning {
                    target_kbps: tuning.quality.kbps(),
                    low_cut: tuning.low_cut,
                    listen_low_cut: tuning.listen_low_cut,
                });
            }
            Command::Audio { options: o } => {
                return self.log(Record::Settings {
                    mute: o.muted,
                    deaf: o.deaf,
                    ptt: o.push_to_talk,
                    noise: o.noise_suppression,
                    echo: o.echo_cancellation,
                    target_kbps: o.tuning.quality.kbps(),
                    low_cut: o.tuning.low_cut,
                    listen_low_cut: o.tuning.listen_low_cut,
                });
            }
            Command::Manage { .. } => "manage",
            Command::Browse { .. } => "browse",
            Command::MemberCard { .. } => "view_member_card",
            Command::Away { .. } => "set_away",
            Command::Direct { .. } => "open_direct",
            Command::Forward { .. } => "forward",
            Command::Targets { .. } => "member_search",
            Command::Chat { request } => match &request.action {
                ChatAction::Send { .. } => "send",
                ChatAction::StartTopic { .. } => "post",
                ChatAction::Edit { .. } => "edit",
                ChatAction::Withdraw { .. } => "withdraw",
                ChatAction::Pin { .. } => "pin",
                _ => return,
            },
            Command::Files { action, .. } => match **action {
                super::FileAction::Upload { .. } => "file_upload",
                super::FileAction::Download { .. } => "file_download",
                super::FileAction::Cancel => "file_cancel",
                super::FileAction::Remove { .. } => "file_remove",
                _ => return,
            },
            Command::Media { action } => match **action {
                MediaAction::Attach { video: true, .. } => "upload_video",
                MediaAction::Attach { .. } => "upload_image",
                MediaAction::Paste { .. } => "paste_image",
                MediaAction::Avatar { .. } | MediaAction::Crop { instance: None, .. } => "avatar",
                MediaAction::ChannelIcon { .. }
                | MediaAction::Crop {
                    instance: Some(_), ..
                } => "channel_icon",
                MediaAction::Cover { .. } => "profile_cover",
                MediaAction::Cosmetic { .. } => "upload_cosmetic",
                MediaAction::Cancel { .. } => "cancel_upload",
                MediaAction::Open { .. } => "preview",
                MediaAction::Cache { clear: true } => "cache_clear",
                MediaAction::Cache { clear: false } => "cache_measure",
                _ => return,
            },
            _ => return,
        });
    }
    pub fn update(&self, update: &Update) {
        self.state(match update {
            Update::Appearance { theme } => {
                return self.log(Record::Appearance {
                    revision: theme.revision,
                    resource_revision: theme.resource_revision,
                    background: theme.background.is_some(),
                    animation: theme.motion.is_some(),
                });
            }
            Update::Ready { .. } => "ready",
            Update::Account { .. } => "account_ready",
            Update::SignedOut => "signed_out",
            Update::Events { online: true } => "ws_online",
            Update::Events { .. } => "ws_offline",
            Update::Mention { .. } => "mention",
            Update::Quality { state } => return self.sample(*state),
            Update::Voice { phase, room } => {
                return self.log(Record::Voice {
                    phase,
                    udp: room.as_ref().map(|r| r.udp),
                    peers: room.as_ref().map_or(0, |r| r.members.len()),
                });
            }
            Update::Audio { state } if state.input_error || state.output_error => {
                return self.log(Record::Audio {
                    input_error: state.input_error,
                    output_error: state.output_error,
                });
            }
            Update::Files {
                event:
                    super::FileEvent::Finished {
                        cancelled: true, ..
                    },
            } => "file_cancelled",
            Update::Files {
                event: super::FileEvent::Finished { success: true, .. },
            } => "file_complete",
            Update::Files {
                event: super::FileEvent::Finished { .. },
            } => "file_failed",
            Update::Submission { success: true, .. } => "submission_ok",
            Update::Submission { .. } => "submission_failed",
            Update::Media {
                event: MediaEvent::Done { success: true, .. },
            } => "upload_ok",
            Update::Media {
                event: MediaEvent::Done { .. },
            } => "upload_failed",
            Update::Media {
                event:
                    MediaEvent::Open {
                        path: Some(_),
                        cached,
                        ..
                    },
            } => {
                if *cached {
                    "preview_disk"
                } else {
                    "preview_downloaded"
                }
            }
            Update::Media {
                event: MediaEvent::Cache { bytes: Some(_) },
            } => "cache_ok",
            Update::Media {
                event: MediaEvent::Cache { bytes: None },
            } => "cache_failed",
            Update::Management { data: Some(_), .. } => "manage_ok",
            Update::Management { .. } => "manage_failed",
            Update::ConnectionCheck {
                accounts, voice, ..
            } if accounts.ok && voice.ok => "check_ok",
            Update::ConnectionCheck { .. } => "check_failed",
            Update::Failure { .. } | Update::AdminFeedback { success: false, .. } => "error",
            _ => return,
        });
    }
}

struct Writer {
    path: PathBuf,
    enabled: bool,
}
fn output(path: &Path, append: bool) -> io::Result<File> {
    let mut opt = OpenOptions::new();
    opt.create(true)
        .write(true)
        .truncate(!append)
        .append(append);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opt.mode(0o600);
    }
    if fs::symlink_metadata(path).is_ok_and(|m| !m.is_file()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    opt.open(path)
}
impl Writer {
    fn new(path: PathBuf) -> Self {
        let enabled = path.join("off").try_exists().is_ok_and(|v| !v);
        Self { path, enabled }
    }
    fn prepare(&self) -> io::Result<()> {
        fs::create_dir_all(&self.path)?;
        if !fs::symlink_metadata(&self.path)?.is_dir() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(())
    }
    fn append(&self, row: Record) -> io::Result<()> {
        self.prepare()?;
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let mut bytes =
            serde_json::to_vec(&serde_json::json!({"ms":time,"data":row,"memory":memory()}))?;
        bytes.push(b'\n');
        let current = self.path.join(LOG);
        if fs::symlink_metadata(&current).is_ok_and(|m| m.len() + bytes.len() as u64 > LIMIT) {
            fs::rename(&current, self.path.join(PREVIOUS))?;
        }
        output(&current, true)?.write_all(&bytes)
    }
    fn apply(&mut self, action: DebugAction) -> io::Result<Option<PathBuf>> {
        self.prepare()?;
        let remove = |name: &str| match fs::remove_file(self.path.join(name)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            r => r,
        };
        match action {
            DebugAction::Status => (),
            DebugAction::Disable => {
                output(&self.path.join("off"), false)?;
                self.enabled = false;
            }
            DebugAction::Enable => {
                remove("off")?;
                self.enabled = true;
            }
            DebugAction::Clear => {
                for name in [LOG, PREVIOUS, EXPORT] {
                    remove(name)?;
                }
            }
            DebugAction::Export => {
                let exported = self.path.join(EXPORT);
                let mut target = output(&exported, false)?;
                for name in [PREVIOUS, LOG] {
                    let source = self.path.join(name);
                    if !source.try_exists()? {
                        continue;
                    }
                    let meta = fs::symlink_metadata(&source)?;
                    if !meta.is_file() || meta.len() > LIMIT {
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                    io::copy(&mut File::open(source)?, &mut target)?;
                }
                target.flush()?;
                return Ok(Some(exported));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arbitrary_fields_are_not_in_the_export() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let trace = Trace::start(
            dir.path(),
            std::sync::Arc::new(move |event| {
                tx.send(event).unwrap();
            }),
        );
        trace.command(&Command::Login {
            host: "sensitive".into(),
            username: "sensitive".into(),
            password: "sensitive".into(),
            invite: Some("sensitive".into()),
            remember: true,
        });
        for cached in [false, true] {
            let event = MediaEvent::Open {
                upload_id: 999,
                path: Some("sensitive".into()),
                video: false,
                cached,
            };
            assert!(
                serde_json::to_value(&event)
                    .unwrap()
                    .get("cached")
                    .is_none()
            );
            trace.update(&Update::Media { event });
        }
        for bytes in [Some(12345678), None] {
            trace.update(&Update::Media {
                event: MediaEvent::Cache { bytes },
            });
        }
        trace.update(&Update::Failure {
            message: "sensitive",
        });
        assert!(trace.action(DebugAction::Export));
        let Update::Debug {
            path: Some(path), ..
        } = rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap()
        else {
            panic!()
        };
        let data = fs::read_to_string(&path).unwrap();
        assert!(data.contains("login") && data.contains("error") && !data.contains("sensitive"));
        for state in [
            "preview_disk",
            "preview_downloaded",
            "cache_ok",
            "cache_failed",
        ] {
            assert!(data.contains(state));
        }
        for line in data.lines() {
            let entry: serde_json::Value = serde_json::from_str(line).unwrap();
            if entry["data"]["event"] == "state" {
                assert_eq!(entry["data"].as_object().unwrap().len(), 2);
            }
        }
        assert!(trace.action(DebugAction::Disable));
        trace.state("unused");
        assert!(trace.action(DebugAction::Clear));
        for _ in 0..2 {
            rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
        }
        assert!(!path.exists() && !Writer::new(dir.path().join("diagnostics")).enabled);
    }
    #[test]
    fn rotation_keeps_only_two_bounded_logs() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = Writer::new(dir.path().to_owned());
        let current = dir.path().join(LOG);
        for _ in 0..3 {
            fs::write(&current, vec![0; LIMIT as usize]).unwrap();
            writer.append(Record::State { kind: "ready" }).unwrap();
        }
        assert!(
            fs::metadata(writer.apply(DebugAction::Export).unwrap().unwrap())
                .unwrap()
                .len()
                <= 2 * LIMIT
        );
        writer.apply(DebugAction::Clear).unwrap();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
