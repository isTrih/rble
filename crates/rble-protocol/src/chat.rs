//! Instance-bound community messaging, v1. A pin is public to the channel.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Mixed,
    VoiceOnly,
    Forum,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub revision: i64,
    pub nickname: String,
    pub avatar: String,
    pub announcement: String,
    pub description: String,
    pub mode: Mode,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Channel {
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

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Run {
    pub text: String,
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
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Content {
    /// Original Markdown for editing. Display clients use the typed runs.
    pub text: String,
    pub runs: Vec<Run>,
    pub card: Option<Card>,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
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
    pub author: i64,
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

/// A permission-filtered snapshot. Never include session ids, device data or IPs.
#[derive(Clone, Serialize, Deserialize)]
pub struct Occupant {
    pub id: i64,
    pub nickname: String,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Preview {
    pub can_join: bool,
    pub can_browse: bool,
    pub announcement: String,
    pub description: String,
    pub members: Vec<Occupant>,
    pub latest: String,
    pub unread: u32,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Community {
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
