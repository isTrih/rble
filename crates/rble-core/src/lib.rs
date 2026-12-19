//! Rble's platform-independent native client. No upstream client or SDK is linked.
#![forbid(unsafe_code)]

pub mod admin;
mod api;
#[cfg(feature = "audio")]
pub mod audio;
#[cfg(feature = "cache")]
pub mod cache;
pub mod chat;
mod check;
pub mod files;
pub mod pictures;
#[cfg(not(target_os = "ios"))]
pub mod updates;
pub mod upload;
pub use check::ConnectionCheck;
mod crypto;
mod endpoint;
pub mod render;
pub mod voice;
use rble_protocol::release::Channel;

// Selected at build time. Neither a community nor a remote theme can opt
// someone into another channel.
pub fn release_channel() -> Channel {
    const TRACK: Channel = match option_env!("RBLE_RELEASE_CHANNEL") {
        None => Channel::Preview,
        Some(value) => match value.as_bytes() {
            b"stable" => Channel::Stable,
            b"beta" => Channel::Beta,
            b"preview" => Channel::Preview,
            _ => panic!("invalid build channel"),
        },
    };
    TRACK
}

pub use api::{
    Client, ConnectionRecord, Device, EventSocket, Grant, Identity, Inventory, Location,
    LoginDevice, MemberCard, Renewal, Session,
};
pub use endpoint::ServerAddress;
pub use rble_protocol::{CosmeticRef, Equipment, config};

#[allow(clippy::all)]
pub mod control {
    include!(concat!(env!("OUT_DIR"), "/mumble_proto.rs"));
}
#[allow(clippy::all)]
pub mod media {
    include!(concat!(env!("OUT_DIR"), "/mumble_udp.rs"));
}

pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid_host")]
    InvalidHost,
    #[error("invalid_certificate")]
    Certificate,
    #[error("transport_error")]
    Transport,
    #[error("timeout")]
    Timeout,
    #[error("invalid_protocol")]
    Protocol,
    #[error("api_{0}")]
    Api(u16, String),
    #[error("voice_rejected_{0}")]
    Rejected(i32),
    #[error("session_revoked")]
    Revoked,
    #[error("voice_disconnected")]
    Disconnected,
    #[error("audio_device")]
    AudioDevice,
    #[error("audio_codec")]
    Codec,
    #[error("cache_unavailable")]
    Cache,
}
impl From<std::io::Error> for Error {
    fn from(_: std::io::Error) -> Self {
        Self::Transport
    }
}
impl From<prost::DecodeError> for Error {
    fn from(_: prost::DecodeError) -> Self {
        Self::Protocol
    }
}
impl From<tokio::time::error::Elapsed> for Error {
    fn from(_: tokio::time::error::Elapsed) -> Self {
        Self::Timeout
    }
}
impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        if e.is_timeout() {
            Self::Timeout
        } else {
            Self::Transport
        }
    }
}
impl From<opus::Error> for Error {
    fn from(_: opus::Error) -> Self {
        Self::Codec
    }
}
