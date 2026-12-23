//! Shared, event-driven native desktop session. Only commands and projected UI
//! state cross the platform boundary. One-time administrative codes are delivered
//! only to the matching request. Session credentials and audio stay in Rust.
#[cfg(target_os = "android")]
mod android;
mod appearance;
pub use appearance::Appearance;
mod checks;
mod community;
mod diagnostics;
pub use checks::CheckLine;
pub use community::{Choice, Place, excerpts};
pub use diagnostics::{DebugAction, Memory, memory};
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub mod emoji;
#[cfg(target_vendor = "apple")]
mod ffi;
mod files;
pub use files::{FileAction, FileEvent};
mod media;
pub use media::{MediaAction, MediaEvent};
pub use rble_core::admin::{
    AccountAction, Distribution, List as AdminList, Operation, PluginAction, ReleaseChannel,
    plugin_file,
};
pub use rble_core::pictures::{
    Artwork, AvatarDraft, BubbleTextBox, Decoration, DecorationKey, FixedRegions, ImportedCosmetic,
    Motion, PastedPhoto, Preview, SliceGrid, bubble_layout, frame_insets,
};
#[cfg(not(target_os = "ios"))]
pub use rble_core::updates;
mod find;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod return_call;
mod room;
mod security;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub use return_call::ReturnCall;
mod session;
#[cfg(any(target_vendor = "apple", target_os = "android"))]
mod slices;
mod timeline;
pub use find::MessageMatch;

pub use rble_core::{
    ConnectionRecord, CosmeticRef, Equipment, Grant, Identity, LoginDevice, MemberCard,
    audio::{
        Devices, Options, Playback, SoundPhase, SoundProgress, Status, VoiceQuality, VoiceTuning,
    },
    chat, config, files as storage, links, render, tables,
    voice::Quality,
};
use rble_core::{Error, Result, ServerAddress};
pub use room::{Navigation, Peer, Room};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc, thread};
pub use timeline::{ChatAction, ChatRequest, ReadingPosition};
use tokio::sync::{mpsc, watch};

#[derive(Clone, Copy, Serialize)]
pub struct Diagnostics {
    #[serde(flatten)]
    pub network: Quality,
    pub playback: Playback,
}

// A module is at most 1 MiB before Base64. Keep normal mobile commands
// small and only admit larger payloads for this explicit admin operation.
#[cfg(any(target_vendor = "apple", target_os = "android", test))]
const MAX_COMMAND: usize = 1536 * 1024;
#[cfg(any(target_vendor = "apple", target_os = "android", test))]
fn decode_command(bytes: &[u8]) -> Option<Command> {
    if bytes.len() > MAX_COMMAND {
        return None;
    }
    let command: Command = serde_json::from_slice(bytes).ok()?;
    if bytes.len() <= 32 * 1024
        || matches!(&command, Command::Manage{action,..} if matches!(**action,Operation::SavePlugin{..}))
    {
        Some(command)
    } else {
        None
    }
}

fn remember_default() -> bool {
    true
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    TablePreview {
        code: String,
    },
    CheckConnection {
        request: u32,
        host: String,
    },
    CheckSound {
        request: u32,
        denoise: bool,
    },
    CancelCheck,
    Login {
        host: String,
        username: String,
        password: String,
        invite: Option<String>,
        #[serde(default = "remember_default")]
        remember: bool,
    },
    Resume {
        host: String,
    },
    Reset {
        host: String,
        code: String,
        password: String,
    },
    Logout,
    Away {
        away: bool,
    },
    MemberCard {
        request: u32,
        member: i64,
    },
    Profile {
        #[serde(default)]
        request: u32,
        nickname: String,
        bio: String,
    },
    Devices,
    Revoke {
        id: String,
    },
    History {
        user_id: Option<i64>,
        #[serde(default)]
        cursor: i64,
    },
    Inventory,
    Files {
        request: u32,
        action: Box<FileAction>,
    },
    Media {
        action: Box<MediaAction>,
    },
    Wear {
        grant_ids: Vec<i64>,
    },
    Join {
        channel: Option<u32>,
    },
    Leave,
    Audio {
        options: Options,
    },
    Tune {
        tuning: VoiceTuning,
    },
    Press {
        down: bool,
    },
    Tunnel {
        enabled: bool,
    },
    #[serde(skip)]
    MemberList {
        channel: Option<String>,
        expanded: bool,
    },
    Level {
        member: u32,
        percent: u16,
    },
    Browse {
        destination: Option<chat::Destination>,
    },
    /// Independent, read-only preview for an expanded desktop call panel.
    VoicePreview {
        destination: Option<chat::Destination>,
    },
    RefreshCommunity,
    Targets {
        request: u32,
        instance: Option<String>,
        query: String,
    },
    Direct {
        request: u32,
        member: i64,
    },
    Forward {
        request: u32,
        destination: chat::Destination,
        upload_id: i64,
        video: bool,
    },
    Chat {
        request: Box<ChatRequest>,
    },
    Manage {
        request: u32,
        action: Box<rble_core::admin::Operation>,
    },
    AdminDirectory,
    ChannelProfile {
        instance: String,
    },
    Layout {
        layout: chat::Layout,
    },
    ConfigureChannel {
        instance: String,
        profile: chat::Profile,
    },
    CreateChannel {
        name: String,
    },
    CreateForum {
        name: String,
    },
    ArchiveChannel {
        instance: String,
    },
    ListAudio,
    Diagnostics,
    Debug {
        action: DebugAction,
    },
    Lifecycle {
        state: Lifecycle,
    },
    PrepareAudio,
    ReopenAudio,
    WakeVoice,
    Refresh,
}
#[derive(Serialize, Clone)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Update {
    TablePreview {
        table: tables::Table,
    },
    MemberCard {
        request: u32,
        card: Option<Box<MemberCard>>,
    },
    ProfileResult {
        request: u32,
        success: bool,
    },
    ReleaseChanged,
    Mention {
        destination: chat::Destination,
        message: i64,
    },
    Appearance {
        theme: Box<Appearance>,
    },
    Debug {
        action: DebugAction,
        enabled: bool,
        path: Option<PathBuf>,
    },
    Files {
        event: FileEvent,
    },
    Media {
        event: MediaEvent,
    },
    ConnectionCheck {
        request: u32,
        accounts: CheckLine,
        voice: CheckLine,
        udp: Option<CheckLine>,
    },
    SoundCheck {
        request: u32,
        state: SoundProgress,
    },
    Ready {
        host: String,
        resumable: bool,
    },
    Busy {
        active: bool,
    },
    PasswordReset {
        message: &'static str,
    },
    Account {
        user: Box<Identity>,
    },
    SignedOut,
    Devices {
        items: Vec<LoginDevice>,
    },
    Quality {
        state: Diagnostics,
    },
    AudioDevices {
        items: Devices,
    },
    Preferences {
        options: Options,
        #[serde(skip)]
        resumable: bool,
        #[serde(skip)]
        restored: bool,
        #[serde(skip)]
        member_lists: rble_core::cache::MemberLists,
    },
    Community {
        items: Vec<Place>,
    },
    VoicePreview {
        destination: chat::Destination,
        items: Vec<(String, String)>,
    },
    Targets {
        request: u32,
        items: Vec<Choice>,
    },
    Direct {
        request: u32,
        destination: Option<chat::Destination>,
    },
    Forward {
        request: u32,
        success: bool,
    },
    Messages {
        snapshot: Option<Box<chat::Snapshot>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        reading: Option<ReadingPosition>,
        /// Only true on the snapshot containing our confirmed outgoing ID.
        follow: bool,
    },
    /// Explicit navigation after the destination snapshot has been loaded.
    MessagePosition {
        destination: chat::Destination,
        target: Option<i64>,
        origin: Option<i64>,
    },
    MessageSearch {
        destination: chat::Destination,
        result: MessageMatch,
    },
    TopicGone {
        destination: chat::Destination,
    },
    Submission {
        nonce: String,
        success: bool,
    },
    Management {
        request: u32,
        data: Option<serde_json::Value>,
    },
    AdminDirectory {
        directory: Box<chat::Directory>,
    },
    ChannelProfile {
        channel: Box<chat::Channel>,
    },
    History {
        user_id: i64,
        cursor: i64,
        more: bool,
        items: Vec<ConnectionRecord>,
    },
    Inventory {
        items: Vec<Grant>,
        equipped: Vec<i64>,
    },
    Voice {
        phase: &'static str,
        room: Option<Box<Room>>,
    },
    Speaking {
        sessions: Vec<u32>,
    },
    Audio {
        state: Status,
    },
    Events {
        online: bool,
    },
    AdminFeedback {
        message: &'static str,
        success: bool,
    },
    Notice {
        message: &'static str,
    },
    Failure {
        message: &'static str,
    },
}
impl Update {
    fn failure(e: &Error) -> Self {
        Self::Failure {
            message: Self::error_message(e),
        }
    }

    fn error_message(e: &Error) -> &'static str {
        match e {
            Error::InvalidHost => "请只填域名或 IP，不需要端口。",
            Error::Certificate => "证书校验失败，请检查服务器地址和证书。",
            Error::Revoked => "会话已失效，请重新登录。",
            Error::Api(401, _) => "账号、密码或验证码不正确。",
            Error::Api(_, s) if s == "self_lockout" => "不能对当前账号执行这项操作。",
            Error::Api(_, s) if s == "invalid_cosmetic" || s == "invalid_kind" => {
                "请检查装扮类型、尺寸与样式。"
            }
            Error::Api(_, s) if s == "invalid_override" => "请检查权限范围，允许和拒绝不能重叠。",
            Error::Api(_, s) if s == "invalid_level" => "请检查等级和经验值。",
            Error::Api(_, s) if s == "role_exists" => "角色名称已存在。",
            Error::Api(_, s) if s == "channel_exists" => "频道名称已存在。",
            Error::Api(_, s) if s == "channel_in_use" => "不能归档默认、受保护或有人使用的频道。",
            Error::Api(403, _) => "没有执行这项操作的权限。",
            Error::Api(429, _) => "操作太频繁，请稍后再试。",
            Error::Api(_, s) if s == "invalid_invite" || s == "invite_unavailable" => {
                "邀请码无效、已过期或已用完。"
            }
            Error::Api(_, s) if s == "invalid_username" => {
                "账号需 3–32 个字符，支持中文、字母、数字和下划线。"
            }
            Error::Api(_, s) if s == "invalid_password" => "请使用 8–128 个字符的密码。",
            Error::Api(_, s) if s == "bad_reset" => {
                "重置码无效、已使用或已过期。请向管理员领取新码。"
            }
            Error::Api(_, s) if s == "invalid_profile" => "请检查昵称和简介的长度。",
            Error::Api(_, s) if s == "invalid_topic" => "请填写标题并检查标签。",
            Error::Api(_, s) if s == "topic_exists" => "这条消息已有讨论。",
            Error::Api(_, s) if s == "topic_locked" => "讨论已锁定或归档。",
            Error::Api(_, s) if s == "message_too_long" => {
                "消息最多 4000 个字符、8 KiB 或 100 行，请分开发送。"
            }
            Error::Api(_, s) if s == "message_too_complex" => {
                "消息格式过多或嵌套过深，请简化排版。"
            }
            Error::Api(_, s) if s == "unsupported_format" => {
                "不支持此格式。请移除 HTML，图片可直接粘贴。"
            }
            Error::Api(_, s) if s == "invalid_message" => "消息无效，请检查正文、特殊字符或附件。",
            Error::Api(_, s) if s == "invalid_link" => "只允许不含登录信息的 HTTP 或 HTTPS 链接。",
            Error::Api(_, s) if s == "pin_limit" => "当前频道最多保留 12 条公共置顶。",
            Error::Api(_, s) if s == "voice_only" => "这是纯语音频道。",
            Error::Api(_, s) if s == "voice_required" => "请先进入对应语音频道。",
            Error::Api(_, s) if s == "channel_changed" => "会话已切换，请在原会话中重试。",
            Error::Api(_, s) if s == "invalid_config" => {
                "请检查生效范围、时间、配色及素材是否可用。"
            }
            Error::Api(_, s) if s == "release_unavailable" => {
                "该通道暂无清单或更新服务暂时不可达。"
            }
            Error::Api(_, s) if s == "invalid_release" => "更新清单无效或已过期。",
            Error::Api(_, s) if s == "release_changed" => "版本已变更，请重新预览。",
            Error::Api(409, s) if s == "config_changed" => {
                "其他管理员已发布新版本。请保留修改并重新载入。"
            }
            Error::Api(409, _) => "当前内容有冲突，请刷新后重试。",
            Error::Api(_, s) if s == "invalid_picture" => {
                "请使用 32 MiB、2400 万像素以内的 JPEG、PNG 或 WebP 图片。"
            }
            Error::Api(_, s) if s == "invalid_video" => {
                "请检查视频格式、时长和大小。单段视频最长 1 小时、最大 256 MiB。"
            }
            Error::Api(_, s) if s == "video_tools" => {
                "系统无法转换此视频。请换用兼容的视频，或安装 FFmpeg 和 ffprobe。"
            }
            Error::Api(_, s) if s == "media_disabled" => "此服务器未开启媒体存储。",
            Error::Api(_, s) if s == "quota_exceeded" => "你的媒体配额已用完。",
            Error::Api(_, s) if s == "storage_full" => "服务器媒体空间不足，请联系管理员。",
            Error::Api(_, s) if s == "upload_failed" => "直传失败，请检查网络或存储服务。",
            Error::Api(400, _) => "提交的内容不符合要求，请检查后重试。",
            Error::Api(_, _) => "服务暂时不可用，请稍后再试。",
            Error::Rejected(_) => "语音服务器拒绝了连接，请核对账号及权限。",
            Error::Timeout => "连接超时，请检查网络后重试。",
            Error::Protocol => "服务器返回的数据不符合 Rble 协议。",
            Error::AudioDevice | Error::Codec => "音频设备不可用，请检查权限和设备设置。",
            Error::Cache => "本地设置或系统凭据存储不可用。",
            Error::Transport | Error::Disconnected => "无法建立安全连接，请检查网络、地址和证书。",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lifecycle {
    Shown,
    Hidden,
    UpdateStarted,
    UpdateFailed,
    UpdateVerified,
}
type Emit = Arc<dyn Fn(Update) + Send + Sync>;
pub struct Desktop {
    trace: diagnostics::Trace,
    tx: mpsc::Sender<Command>,
    voice: watch::Sender<room::Intent>,
    checks: Arc<checks::Checks>,
}

#[derive(Clone)]
pub struct Configuration {
    pub directory: PathBuf,
    /// Test trust is confined to the loopback endpoint and a separate cache.
    pub loopback_ca: Option<Vec<u8>>,
}
// Android's AVD routes this address directly to the developer's loopback.
// Production builds never read the private test CA.
#[cfg(all(target_os = "android", debug_assertions))]
const TEST_HOST: &str = "10.0.2.2";
#[cfg(not(all(target_os = "android", debug_assertions)))]
const TEST_HOST: &str = "127.0.0.1";
impl Configuration {
    pub fn local(directory: PathBuf) -> Self {
        Self {
            directory,
            loopback_ca: None,
        }
    }
    fn client(&self, host: &str) -> Result<rble_core::Client> {
        let server = ServerAddress::new(host)?;
        if self.loopback_ca.is_some() && server.host() != TEST_HOST {
            return Err(Error::InvalidHost);
        }
        rble_core::Client::new(server, self.loopback_ca.as_deref())
    }
}
impl Drop for Desktop {
    fn drop(&mut self) {
        self.checks.available(false);
        self.voice.send_modify(room::Intent::leave);
    }
}
impl Desktop {
    pub fn start(
        config: Configuration,
        send: impl Fn(Update) + Send + Sync + 'static,
    ) -> Result<Self> {
        Self::start_with_cache(config, None, 0, send)
    }

    pub fn start_with_cache(
        config: Configuration,
        media_directory: Option<PathBuf>,
        build: u32,
        send: impl Fn(Update) + Send + Sync + 'static,
    ) -> Result<Self> {
        let media_root = if config.loopback_ca.is_some() {
            None
        } else {
            media_directory
        };
        let (tx, rx) = mpsc::channel(64);
        let (voice, _) = watch::channel(room::Intent::default());
        let state = voice.clone();
        let sink: Emit = Arc::new(send);
        let trace = diagnostics::Trace::start(&config.directory, sink.clone());
        let observer = trace.clone();
        let emit: Emit = Arc::new(move |event| {
            observer.update(&event);
            sink(event)
        });
        let samples = trace.clone();
        // Socket tasks run independently of Keychain, SQLite and UI projection.
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("rble-network")
            .enable_all()
            .build()?;
        let checks = Arc::new(checks::Checks::new(
            config.clone(),
            rt.handle().clone(),
            emit.clone(),
        ));
        let gate = checks.clone();
        thread::Builder::new()
            .name("rble-session".into())
            .spawn(move || {
                // Give UDP, TLS fallback and the mixer handoff a private executor.
                // The runtime is owned by this OS thread so teardown never blocks
                // a Tokio worker. Media, SQLite and UI jobs cannot run on it.
                let voice_rt = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(1)
                    .thread_name("rble-voice-net")
                    .enable_all()
                    .build();
                let result = voice_rt.map_err(Error::from).and_then(|voice_rt| {
                    rt.block_on(session::run(
                        config,
                        rx,
                        state,
                        &emit,
                        &gate,
                        session::Workers {
                            voice: voice_rt.handle(),
                            trace: samples,
                            build,
                            media_root,
                        },
                    ))
                });
                if let Err(e) = result {
                    emit(Update::failure(&e));
                }
            })?;
        Ok(Self {
            tx,
            voice,
            checks,
            trace,
        })
    }
    // Includes the interval before the UI receives its first connecting
    // event, channel moves, and reconnects during server maintenance.
    pub fn voice_active(&self) -> bool {
        self.voice.borrow().enabled
    }
    pub fn lifecycle(&self, event: Lifecycle) {
        self.trace.state(match event {
            Lifecycle::Shown => "shown",
            Lifecycle::Hidden => "hidden",
            Lifecycle::UpdateStarted => "update_started",
            Lifecycle::UpdateFailed => "update_failed",
            Lifecycle::UpdateVerified => "update_verified",
        });
    }
    /// Direct, level-triggered control. Neither disk access, network calls nor
    /// the ordinary UI command queue can delay a mute, release or disconnect.
    pub fn dispatch(&self, command: Command) -> bool {
        if self.tx.is_closed() {
            return false;
        }
        if let Command::Debug { action } = command {
            return self.trace.action(action);
        }
        if let Command::Lifecycle { state } = command {
            self.lifecycle(state);
            return true;
        }
        self.trace.command(&command);
        if matches!(
            command,
            Command::Login { .. }
                | Command::Resume { .. }
                | Command::Reset { .. }
                | Command::Logout
                | Command::Join { .. }
                | Command::Leave
                | Command::ReopenAudio
        ) {
            self.checks.cancel();
        }
        match command {
            Command::CheckConnection { request, host } => {
                return !self.voice.borrow().enabled && self.checks.connection(request, host);
            }
            Command::CheckSound { request, denoise } => {
                return !self.voice.borrow().enabled && self.checks.sound(request, denoise);
            }
            Command::CancelCheck => self.checks.cancel(),
            Command::Press { down } => self.voice.send_modify(|state| {
                let pressed =
                    down && state.enabled && state.audio.push_to_talk && !state.audio.muted;
                if state.audio.pressed && !pressed {
                    state.suspend(false);
                }
                state.audio.pressed = pressed;
            }),
            // Changing codec/DSP preferences must not release a held PTT key.
            Command::Tune { tuning } => self.voice.send_modify(|state| state.audio.tuning = tuning),
            Command::Audio { mut options } => {
                options.pressed = false;
                self.voice.send_modify(|state| {
                    if state.audio != options {
                        state.suspend(options.deaf || options.output != state.audio.output);
                        state.audio = options;
                    }
                });
            }
            Command::Join { channel: Some(id) } if id >= 2_000_000_000 => return false,
            Command::Join { channel } => self.voice.send_modify(|state| {
                state.suspend(false);
                state.enabled = true;
                state.channel = channel;
                state.audio.pressed = false;
                state.attempt = state.attempt.wrapping_add(1);
            }),
            Command::Leave => self.voice.send_modify(room::Intent::leave),
            // Interrupt retry backoff only. Foregrounding must never join
            // a different room, restart healthy audio or re-enable a call.
            Command::WakeVoice => self.voice.send_modify(|state| {
                state.wake = state.wake.wrapping_add(1);
            }),
            // Do not change the member's mute state, save new preferences or
            // signal a network leave while iOS renegotiates a headset.
            Command::PrepareAudio => self.voice.send_modify(|state| {
                if state.enabled {
                    state.suspend(true);
                    state.audio.pressed = false;
                    state.routing = true;
                }
            }),
            Command::ReopenAudio => self.voice.send_modify(|state| {
                state.suspend(true);
                state.audio.pressed = false;
                state.routing = false;
                state.route = state.route.wrapping_add(1);
            }),
            Command::Diagnostics => self.voice.send_modify(|state| {
                state.diagnostics = state.diagnostics.wrapping_add(1);
            }),
            Command::Tunnel { enabled } => self.voice.send_modify(|state| state.tunnel = enabled),
            other => {
                if matches!(other, Command::Logout) {
                    self.voice.send_modify(room::Intent::leave);
                }
                return self.tx.try_send(other).is_ok();
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn urgent_controls_bypass_a_full_session_queue() {
        let (tx, _rx) = mpsc::channel(1);
        let (voice, state) = watch::channel(room::Intent::default());
        let checks = Arc::new(checks::Checks::new(
            Configuration::local(PathBuf::new()),
            tokio::runtime::Handle::current(),
            Arc::new(|_| {}),
        ));
        let app = Desktop {
            tx,
            voice,
            checks,
            trace: Default::default(),
        };
        assert!(app.dispatch(Command::Refresh));
        assert!(app.dispatch(Command::CancelCheck));
        assert!(!app.dispatch(Command::CheckConnection {
            request: 1,
            host: "".into()
        }));
        assert!(!app.dispatch(Command::Refresh));
        assert!(app.dispatch(Command::Join { channel: None }));
        let mut options = Options {
            muted: false,
            push_to_talk: true,
            deaf: true,
            ..Default::default()
        };
        assert!(app.dispatch(Command::Audio {
            options: options.clone()
        }));
        assert!(app.dispatch(Command::Press { down: true }));
        assert!(state.borrow().audio.pressed);
        let before = state.borrow().clone();
        assert!(app.dispatch(Command::Press { down: false }));
        assert!(!state.borrow().audio.pressed);
        assert!(app.dispatch(Command::Press { down: true }));
        // A busy receiver may only see the last press. The intervening
        // release must still force a new recording epoch.
        assert_eq!(before.audio, state.borrow().audio);
        assert_ne!(before.cutoff, state.borrow().cutoff);
        assert!(app.dispatch(Command::Join { channel: Some(11) }));
        let attempt = state.borrow().attempt;
        assert!(app.dispatch(Command::WakeVoice));
        assert_eq!(state.borrow().attempt, attempt);
        assert_eq!(state.borrow().wake, 1);
        assert_eq!(state.borrow().channel, Some(11));
        assert_eq!(state.borrow().audio, options);
        assert!(app.dispatch(Command::PrepareAudio));
        assert!(state.borrow().routing);
        assert_eq!(state.borrow().audio, options);
        assert!(app.dispatch(Command::ReopenAudio));
        assert!(!state.borrow().routing);
        assert_eq!(state.borrow().audio, options);
        assert_eq!(state.borrow().attempt, attempt);
        options.muted = true;
        assert!(app.dispatch(Command::Audio { options }));
        assert!(app.dispatch(Command::Press { down: true }));
        assert!(state.borrow().audio.muted && !state.borrow().audio.pressed);
        assert!(app.dispatch(Command::PrepareAudio));
        assert!(app.dispatch(Command::Leave));
        assert!(!state.borrow().routing);
        assert!(app.dispatch(Command::WakeVoice));
        assert!(!state.borrow().enabled && state.borrow().channel.is_none());
    }
}

#[cfg(test)]
mod admin_input_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn larger_bridge_commands_are_exclusive_to_wasm_installation() {
        let mut body = json!({"op":"manage","request":12,"action":{"kind":"save_plugin","body":{"module":"A".repeat(1400000)}}});
        assert!(decode_command(body.to_string().as_bytes()).is_some());
        body["action"]["kind"] = json!("create_bot");
        assert!(decode_command(body.to_string().as_bytes()).is_none());
        assert!(decode_command(&vec![0; MAX_COMMAND + 1]).is_none());
        assert!(decode_command(br#"{"op":"manage","request":14,"action":{"kind":"plugin","action":"../../me","id":1,"revision":1}}"#).is_none());
    }
}
