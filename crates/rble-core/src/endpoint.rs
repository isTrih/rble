use crate::{Error, Result};
use rustls::pki_types::ServerName;
use std::net::IpAddr;

pub const DEFAULT_HOST: &str = "chat.trih.top";
pub const VOICE_PORT: u16 = 64738;
pub const ACCOUNT_PORT: u16 = 64739;
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ServerAddress(String);
impl Default for ServerAddress {
    fn default() -> Self {
        Self(DEFAULT_HOST.into())
    }
}
impl ServerAddress {
    /// Clients accept a hostname or IP literal, never a URL, port, credentials, or path.
    pub fn new(host: &str) -> Result<Self> {
        let raw = host.trim();
        if raw.is_empty() {
            return Ok(Self::default());
        }
        let name = raw
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(raw);
        if let Ok(ip) = name.parse::<IpAddr>() {
            let ip = ip.to_canonical();
            if ip.is_unspecified() || ip.is_multicast() {
                return Err(Error::InvalidHost);
            }
            return Ok(Self(ip.to_string()));
        }
        if raw.len() > 253
            || !raw.is_ascii()
            || raw.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            || raw.split('.').any(|s| {
                s.is_empty()
                    || s.len() > 63
                    || s.starts_with('-')
                    || s.ends_with('-')
                    || !s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            })
        {
            return Err(Error::InvalidHost);
        }
        let addr = Self(raw.to_ascii_lowercase());
        let url = reqwest::Url::parse(&addr.api_root()).map_err(|_| Error::InvalidHost)?;
        if url.host_str() != Some(addr.host()) {
            return Err(Error::InvalidHost);
        }
        addr.server_name()?;
        Ok(addr)
    }
    pub fn host(&self) -> &str {
        &self.0
    }
    pub fn voice_port(&self) -> u16 {
        VOICE_PORT
    }
    pub fn api_root(&self) -> String {
        format!("{}/api/v1", self.account_origin())
    }
    pub(crate) fn account_origin(&self) -> String {
        let label = if self.0.contains(':') {
            format!("[{}]", self.0)
        } else {
            self.0.clone()
        };
        format!("https://{label}:{ACCOUNT_PORT}")
    }
    pub(crate) fn server_name(&self) -> Result<ServerName<'static>> {
        ServerName::try_from(self.0.clone()).map_err(|_| Error::InvalidHost)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn host_field_never_changes_ports() {
        assert_eq!(
            ServerAddress::new("").unwrap().api_root(),
            "https://chat.trih.top:64739/api/v1"
        );
        for (input, expected) in [
            ("Example.ORG", "example.org"),
            ("192.0.2.4", "192.0.2.4"),
            ("[::1]", "::1"),
            ("2001:db8::1", "2001:db8::1"),
        ] {
            let server = ServerAddress::new(input).unwrap();
            assert_eq!(server.host(), expected);
            assert_eq!(server.voice_port(), 64738);
        }
        for bad in [
            "a:443",
            "xx..net",
            "a/path",
            "https://x",
            "user@host",
            "127.1",
            "127.0.0.1:64738",
            "0.0.0.0",
            "::ffff:0.0.0.0",
            "[::ffff:224.0.0.1]",
            "x?a=1",
            "x#y",
            "[::1]:8080",
        ] {
            assert!(ServerAddress::new(bad).is_err())
        }
    }
}
