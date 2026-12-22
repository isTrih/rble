//! Control plane only. A client PUTs each file directly to the supplied S3
//! endpoint. Neither an application token nor a file body belongs in that API.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    Avatar,
    ProfileCover,
    ChannelIcon,
    Cosmetic,
    Image,
    Video,
    Icon,
    Theme,
    Release,
    Patch,
    File,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileMeta {
    pub mime: String,
    pub bytes: u64,
    /// Lowercase, hexadecimal SHA-256 of the exact encoded file.
    pub sha256: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub duration_ms: u32,
}

impl FileMeta {
    /// Metadata for a primary still or animation. Validate before using a digest in a cache path.
    pub fn visual(&self, key: &str) -> bool {
        (1..=32 * 1024 * 1024).contains(&self.bytes)
            && (1..=4096).contains(&self.width)
            && (1..=4096).contains(&self.height)
            && self.duration_ms <= 120_000
            && self.sha256.len() == 64
            && self
                .sha256
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            && (key.ends_with("/animated") && self.duration_ms > 0
                || key.ends_with("/primary") && self.duration_ms == 0)
    }
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Upload {
    pub purpose: Purpose,
    /// Stable channel instance, never a recycled voice channel number.
    pub channel: Option<String>,
    pub primary: FileMeta,
    /// Thumbnail for images, poster for videos, animation for avatars
    /// and cosmetics. A static primary is mandatory for both of the latter.
    pub variant: Option<FileMeta>,
}

impl Upload {
    pub fn parts(&self) -> impl Iterator<Item = (&'static str, &FileMeta)> {
        let kind = match self.purpose {
            Purpose::Image => "thumbnail",
            Purpose::Video => "poster",
            _ => "animated",
        };
        std::iter::once(("primary", &self.primary)).chain(self.variant.as_ref().map(|v| (kind, v)))
    }
}

/// Reuse is deliberately owner scoped. A stranger cannot probe a private
/// attachment by providing its digest.
#[derive(Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Reservation {
    Upload { ticket: Ticket },
    Reused { media: Media },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileRequest {
    pub instance: String,
    pub name: String,
    pub primary: FileMeta,
}
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct Folder {
    pub instance: String,
    pub channel: u32,
    pub name: String,
    pub count: u32,
    pub can_upload: bool,
}
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct ChannelFile {
    pub id: i64,
    pub name: String,
    pub bytes: u64,
    pub created_at: i64,
    pub uploader: String,
    pub sha256: String,
    pub can_delete: bool,
}
#[derive(Serialize, Deserialize, Clone)]
pub struct FilePage {
    pub folders: Vec<Folder>,
    pub current: Option<Folder>,
    pub files: Vec<ChannelFile>,
    pub before: Option<i64>,
}

/// A range is signed and must be sent exactly. Each chunk requires fresh
/// authorization. Applications must never store, share or log this URL.
pub const DOWNLOAD_CHUNK: u64 = 1024 * 1024;
#[derive(Serialize, Deserialize)]
pub struct Download {
    pub url: String,
    pub range: String,
    pub bytes: u64,
    pub sha256: String,
}

pub fn safe_file_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|p| {
        stem.strip_prefix(p).is_some_and(|v| {
            matches!(
                v,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    !name.is_empty() && name.len()<=240 && name.chars().count()<=180 && name.trim()==name
        && !name.ends_with('.') && !reserved && !name.chars().any(|c|c.is_control() ||
            matches!(c,'/'|'\\'|':'|'*'|'?'|'"'|'<'|'>'|'|'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{200e}'|'\u{200f}'))
}

/// Deliberately no Debug impl. A grant is a short-lived bearer capability.
#[derive(Serialize, Deserialize)]
pub struct PutGrant {
    pub kind: String,
    pub url: String,
    pub headers: BTreeMap<String, String>,
}
#[derive(Serialize, Deserialize)]
pub struct Ticket {
    pub id: i64,
    pub expires_at: i64,
    pub confirm_until: i64,
    pub uploads: Vec<PutGrant>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Object {
    pub kind: String,
    pub key: String,
    pub metadata: FileMeta,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Media {
    pub id: i64,
    pub purpose: Purpose,
    pub objects: Vec<Object>,
    pub public_base_url: String,
    pub confirmed_at: i64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Usage {
    pub enabled: bool,
    pub quota_bytes: u64,
    pub used_bytes: u64,
    pub reserved_bytes: u64,
    pub pending: u32,
    pub public_base_url: Option<String>,
}

impl FileMeta {
    /// Exact, closed set of headers sent to storage. Clients recompute these
    /// from their own files and never forward arbitrary server-supplied fields.
    pub fn put_headers(&self) -> Option<BTreeMap<String, String>> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        if !self.sha256.is_ascii() || self.sha256.len() != 64 {
            return None;
        }
        let mut digest = [0; 32];
        for (i, byte) in digest.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&self.sha256[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(BTreeMap::from([
            ("content-length".into(), self.bytes.to_string()),
            ("content-type".into(), self.mime.clone()),
            ("if-none-match".into(), "*".into()),
            ("x-amz-checksum-sha256".into(), STANDARD.encode(digest)),
        ]))
    }
}
