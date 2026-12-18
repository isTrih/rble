//! Shared wire data only. Parsing, authorization and storage belong to the server.
#![forbid(unsafe_code)]
pub mod chat;

/// Shared by login validation and native device identification. Tools running
/// on server operating systems use the explicit fallback.
pub const DEVICE_PLATFORMS: &[&str] = &["windows", "macos", "android", "ios", "unknown"];
