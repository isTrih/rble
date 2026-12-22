//! Shared wire data only. Parsing, authorization and storage belong to the server.
#![forbid(unsafe_code)]
pub mod bubble;
pub mod chat;
pub mod config;
pub mod media;
pub mod release;
pub mod resources;
pub mod slices;

/// Public appearance is a list per slot, in the wearer's chosen order.
/// Ownership identifiers and expiry times belong to private inventory only.
pub type Equipment = std::collections::BTreeMap<String, Vec<CosmeticRef>>;

#[derive(Clone, Default, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CosmeticRef {
    pub id: i64,
    pub asset_id: i64,
    pub revision: i64,
    /// Plain text fallback for a badge or title. Older servers omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// A text title has a stable catalog revision, but no artwork to request.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub text_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Use the image alone. The label remains available for accessibility.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub image_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_color: Option<String>,
}

/// Shared by login validation and native device identification. Tools running
/// on server operating systems use the explicit fallback.
pub const DEVICE_PLATFORMS: &[&str] = &["windows", "macos", "android", "ios", "watchos", "unknown"];
