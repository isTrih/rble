//! Rble identity service. The HTTP API and the local voice adapter share one policy engine.
#![forbid(unsafe_code)]
mod api;
mod auth;
mod channel_jobs;
mod chat;
mod config;
mod console;
mod cosmetics;
mod db;
mod directory;
mod error;
mod events;
mod extensions;
mod geo;
mod media;
mod policy;
mod releases;
mod rich;
mod security;
mod users;
#[cfg(unix)]
pub mod voice;
mod ws;

pub use api::{router, router_with_admin};
pub use db::{Seed, Service, Startup};
pub use error::{Error, Result};
pub use geo::RegionDb;
pub use media::{Storage, StorageConfig};
pub use policy::Permissions;
