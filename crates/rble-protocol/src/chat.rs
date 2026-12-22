//! Instance-bound community messaging, v1. A pin is public to the channel.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Mixed,
    VoiceOnly,
    Forum,
    /// Never joinable by voice or part of the public directory.
    Direct,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// Update only. None leaves the picture alone, zero restores the fallback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_upload_id: Option<i64>,
    pub revision: i64,
    pub nickname: String,
    pub avatar: String,
    pub announcement: String,
    pub description: String,
    pub mode: Mode,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Channel {
    /// Outside the strict legacy Profile object so old readers still work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_upload_id: Option<i64>,
    pub id: u32,
    pub instance: String,
    pub profile: Profile,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub label: String,
    pub value: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Card {
    pub title: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub fields: Vec<Field>,
    pub url: Option<String>,
}

/// Reserved for separately authorized applications. Member drafts cannot publish cards.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InteractiveCardV1 {
    pub app_id: String,
    pub card: Card,
    pub actions: Vec<ActionV1>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionV1 {
    pub action_id: String,
    pub label: String,
}

/// Only an upload reference or an explicitly external URL crosses the chat
/// boundary. Never accept storage keys, pre-signed targets or HTML from a post.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Attachment {
    Image { upload_id: i64 },
    Video { upload_id: i64 },
    ExternalImage { url: String },
    ExternalVideo { url: String },
}

impl Attachment {
    pub fn upload_id(&self) -> Option<i64> {
        match self {
            Self::Image { upload_id } | Self::Video { upload_id } => Some(*upload_id),
            _ => None,
        }
    }
    pub fn is_video(&self) -> bool {
        matches!(self, Self::Video { .. } | Self::ExternalVideo { .. })
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub text: String,
    /// Legacy clients may send null. A value is rejected by the member API.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card: Option<Card>,
    /// Omit on edit to preserve existing attachments, including for old clients.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<Attachment>>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Send {
    /// Client-generated idempotency key, scoped to this author and channel.
    pub nonce: String,
    pub reply_to: Option<i64>,
    pub body: Draft,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case", tag = "kind", content = "id")]
pub enum Mention {
    Member(i64),
    Role(i64),
    Everyone,
}

impl Mention {
    pub fn token(self) -> String {
        match self {
            Self::Member(id) => format!("@{{member:{id}}}"),
            Self::Role(id) => format!("@{{role:{id}}}"),
            Self::Everyone => "@{all}".into(),
        }
    }
}

/// Public portrait only. No ownership IDs, grants or private member details.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Portrait {
    pub avatar_asset_id: Option<i64>,
    pub equipment: crate::Equipment,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct TargetChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portrait: Option<Portrait>,
    pub target: Mention,
    pub name: String,
}

/// Local display data for native views. Never accept an embed from a server,
/// a stored message, a forwarded attachment, or user-authored HTML.
#[derive(Clone, Serialize, PartialEq, Eq)]
pub struct VideoLink {
    pub src: String,
    pub label: String,
}

/// Derived locally from a complete, literal remote assistance invitation.
/// Never deserialize these actions from messages or bots.
#[derive(Clone, Serialize, PartialEq, Eq)]
pub struct RemoteInvite {
    pub device: String,
    pub code: String,
    pub url: String,
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Run {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mention: Option<Mention>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub bold: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub strike: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub code: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub quote: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub player: Option<VideoLink>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub assist: Option<RemoteInvite>,
    /// Literal invitation identified by the client, never trusted from a message.
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
}

/// Pixel dimensions of the confirmed image, after orientation and compression.
/// The ratio is width / height. This read-only hint is never part of a draft.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageSize {
    pub upload_id: i64,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Content {
    /// Original Markdown for editing. Display clients use the typed runs.
    pub text: String,
    pub runs: Vec<Run>,
    pub card: Option<Card>,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    // Older clients reject unknown fields inside Attachment, but can ignore
    // this optional sibling. Match by upload ID, never by array position.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub image_sizes: Vec<ImageSize>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Quote {
    pub id: i64,
    pub nickname: String,
    /// Empty when the original has been withdrawn.
    pub summary: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Message {
    pub id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor: Option<i64>,
    pub author: i64,
    /// Coarse platform of the authenticated sending session. Absent on older
    /// posts and service-generated messages. Never a permission signal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// Older servers omit this. A delayed profile fetch must never revert
    /// the author shown on a more recent message or channel pin.
    #[serde(default)]
    pub profile_revision: i64,
    pub nickname: String,
    pub equipment: crate::Equipment,
    #[serde(default)]
    pub avatar_asset_id: Option<i64>,
    pub created_at: i64,
    pub edited_at: Option<i64>,
    pub content: Option<Content>,
    pub quote: Option<Quote>,
    pub pinned: bool,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Access {
    pub send: bool,
    #[serde(default)]
    pub create_topic: bool,
    #[serde(default)]
    pub upload: bool,
    pub pin: bool,
    pub moderate: bool,
    pub configure: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub channel: Channel,
    pub access: Access,
    pub revision: i64,
    pub messages: Vec<Message>,
    pub pins: Vec<Message>,
    pub before: Option<i64>,
    pub delta: bool,
    #[serde(default)]
    pub topics: Vec<Topic>,
    #[serde(default)]
    pub topic: Option<Topic>,
    #[serde(default)]
    pub more_topics: Option<i64>,
    /// Last message read by the other member. Only present on direct conversations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_read: Option<i64>,
    /// The first post is independent of the reply pagination window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opener: Option<Box<Message>>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Topic {
    pub id: i64,
    pub title: String,
    pub tags: Vec<String>,
    pub summary: String,
    pub author: i64,
    pub nickname: String,
    pub created_at: i64,
    pub last_active: i64,
    pub last_message: i64,
    pub replies: i64,
    pub pinned: bool,
    pub locked: bool,
    pub archived: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewTopic {
    pub title: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Exactly one of a forum post or a source message for a thread.
    pub post: Option<Send>,
    pub source: Option<i64>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopicSettings {
    pub pinned: Option<bool>,
    pub locked: Option<bool>,
    pub archived: Option<bool>,
}

/// Visual sections are deliberately not voice nodes. A section has no
/// address, participants or voice connection, even if its list is empty.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Section {
    pub title: String,
    pub channels: Vec<String>,
}
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    pub revision: i64,
    pub default_channel: Option<String>,
    pub sections: Vec<Section>,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Listing {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_upload_id: Option<i64>,
    pub id: u32,
    pub instance: String,
    pub name: String,
    pub nickname: String,
    pub avatar: String,
    pub mode: Mode,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Directory {
    pub layout: Layout,
    pub channels: Vec<Listing>,
}

/// The last measured path to the voice server. RTT is reported by the
/// speaking/listening client. Only the server samples uplink loss and late
/// arrivals. An idle listener has no statistically useful packet window.
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VoiceTransport {
    Udp,
    Tls,
}
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LinkGrade {
    Good,
    Fair,
    Poor,
}
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Measurements {
    pub transport: VoiceTransport,
    pub rtt_ms: u16,
    pub loss_per_mille: Option<u16>,
    pub late_per_mille: Option<u16>,
}
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct LinkQuality {
    pub grade: LinkGrade,
    #[serde(flatten)]
    pub stats: Measurements,
}
impl Measurements {
    pub fn assess(self) -> Option<LinkQuality> {
        let loss = self.loss_per_mille.unwrap_or(0);
        let late = self.late_per_mille.unwrap_or(0);
        if self.rtt_ms > 10000
            || loss > 1000
            || late > 1000
            || self.loss_per_mille.is_some() != self.late_per_mille.is_some()
            || (self.transport == VoiceTransport::Tls && self.loss_per_mille.is_some())
        {
            return None;
        }
        let grade = if self.rtt_ms >= 180 || loss >= 50 || late >= 100 {
            LinkGrade::Poor
        } else if self.rtt_ms >= 90
            || loss >= 10
            || late >= 30
            || self.transport == VoiceTransport::Tls
        {
            LinkGrade::Fair
        } else {
            LinkGrade::Good
        };
        Some(LinkQuality { stats: self, grade })
    }
}

/// A permission-filtered snapshot. Never include device IDs, versions, session IDs or IPs.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Occupant {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub away: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portrait: Option<Portrait>,
    /// Present only to moderators allowed to act on this member. Independent
    /// of client mute and of the native voice server's other restrictions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_mute: Option<bool>,
    pub id: i64,
    pub nickname: String,
    /// The device family of the current call, independent of concurrent logins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality: Option<LinkQuality>,
}
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Preview {
    /// The other participant in a direct conversation, even before any post.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_id: Option<i64>,
    /// Explicit per-account status, independent of an online or voice connection.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub peer_away: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portrait: Option<Portrait>,
    pub can_join: bool,
    pub can_browse: bool,
    pub announcement: String,
    pub description: String,
    pub members: Vec<Occupant>,
    pub latest: String,
    /// Zero / empty for a new, guarded, or voice-only conversation. The
    /// global message sequence is stable across same-second deliveries.
    #[serde(default)]
    pub latest_id: i64,
    #[serde(default)]
    pub latest_at: i64,
    #[serde(default)]
    pub latest_by: String,
    pub unread: u32,
    #[serde(default)]
    pub mentions: u32,
    /// A thread with an unread mention, if present.
    #[serde(default)]
    pub mention_topic: Option<i64>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Direct {
    pub room: Listing,
    pub preview: Preview,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Community {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub direct: Vec<Direct>,
    #[serde(flatten)]
    pub directory: Directory,
    pub previews: std::collections::BTreeMap<String, Preview>,
}

/// Future jukebox integration. A command is scoped by the authenticated
/// channel instance. The host resolves opaque track IDs, never arbitrary URLs.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum JukeboxCommandV1 {
    Enqueue { track_id: String },
    Remove { queue_id: String },
    VoteSkip { queue_id: String },
    Pause,
    Resume,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct NowPlayingV1 {
    pub instance: String,
    pub revision: i64,
    pub queue_id: String,
    pub title: String,
    pub requested_by: i64,
    pub position_ms: u64,
    pub paused: bool,
}
/// Applications will implement this boundary in a controlled host. No music
/// playback, stream ingestion or network handlers are enabled by default.
pub trait JukeboxV1 {
    type Error;
    fn command(
        &self,
        instance: &str,
        actor: i64,
        command: JukeboxCommandV1,
    ) -> Result<(), Self::Error>;
    fn now_playing(&self, instance: &str) -> Result<Option<NowPlayingV1>, Self::Error>;
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Pending,
    Applied,
    Rejected,
    Expired,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ChannelJob {
    pub id: i64,
    pub instance: String,
    pub action: String,
    pub state: JobState,
}
