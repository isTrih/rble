//! Control plane only. A client PUTs each file directly to the supplied S3
//! endpoint. Neither an application token nor a file body belongs in that API.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    Avatar,
    Cosmetic,
    Image,
    Video,
    Icon,
    Theme,
    Release,
    Patch,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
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
