//! Only user-initiated requests to the public ZSFT index and vetted sources.
//! Never interpret CSS or let a catalog response supply a URL or filesystem path.
use reqwest::{blocking::Client, redirect::Policy};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{fs, io::Read, path::Path, time::Duration};

pub type Result<T> = std::result::Result<T, &'static str>;
pub const MAX_FONT: usize = 36 * 1024 * 1024;
const NETWORK: &str = "字体服务暂时不可用，请稍后重试或导入本地字体。";
const FORMAT: &str = "无法读取此字体，请选择完整的 TTF、OTF 或 WOFF2 文件。";
const API: &str = "https://fontsapi.zeoseven.com";

#[derive(Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub nick: Vec<String>,
    #[serde(default)]
    pub p: Vec<String>,
    pub woff2: bool,
}

impl Entry {
    pub fn direct(&self) -> bool {
        self.woff2 || upstream(&self.id).is_some()
    }
    pub fn matches(&self, term: &str) -> bool {
        term.is_empty()
            || self.id == term
            || self.name.to_lowercase().contains(term)
            || self
                .nick
                .iter()
                .chain(&self.p)
                .any(|label| label.to_lowercase().contains(term))
    }
}

// Large Chinese families use split CSS on ZSFT. For these families the
// original upstream releases provide a complete, pinned native face.
fn upstream(id: &str) -> Option<(&'static str, &'static str)> {
    match id {
        "19" => Some((
            "lxgw/LxgwNeoXiHei/releases/download/v1.309/LXGWNeoXiHei.ttf",
            "2e938517d1bb2d23c452829bac6c2830a4577d9eebbad22445c5c4191eb4308f",
        )),
        "292" => Some((
            "lxgw/LxgwWenKai/releases/download/v1.530/LXGWWenKai-Regular.ttf",
            "2d73eea94ad808999d90c0000c239a84a33b09d4bc6ab6c5b8bbf1eda8a7fc8b",
        )),
        "293" => Some((
            "lxgw/LxgwWenKai/releases/download/v1.530/LXGWWenKaiMono-Regular.ttf",
            "895ce1d2fa00d5ca3bec0329d38e3190454f4b5fa7b4733f491c419faf9753a1",
        )),
        _ => None,
    }
}

fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 20
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
fn get(url: &str, limit: usize) -> Result<Vec<u8>> {
    let reply = Client::builder()
        .https_only(true)
        .redirect(Policy::custom(|attempt| {
            if attempt.previous().len() < 3
                && attempt.url().scheme() == "https"
                && matches!(
                    attempt.url().host_str(),
                    Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
                )
            {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .connect_timeout(Duration::from_secs(7))
        .timeout(Duration::from_secs(70))
        .user_agent("Rble/0.2.0 (+https://github.com/isTrih/rble)")
        .build()
        .map_err(|_| NETWORK)?
        .get(url)
        .send()
        .map_err(|_| NETWORK)?;
    if !reply.status().is_success() || reply.content_length().is_some_and(|n| n > limit as u64) {
        return Err(NETWORK);
    }
    let mut bytes = Vec::new();
    reply
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| NETWORK)?;
    if bytes.len() > limit {
        return Err(NETWORK);
    }
    Ok(bytes)
}
pub fn list() -> Result<Vec<Entry>> {
    let mut items: Vec<Entry> =
        serde_json::from_slice(&get(&format!("{API}/opendata/all"), 1024 * 1024)?)
            .map_err(|_| NETWORK)?;
    items.retain(|e| {
        safe_id(&e.id)
            && e.id != "387"
            && !e.name.trim().is_empty()
            && e.name.len() < 256
            && !e.name.contains(char::is_control)
    });
    items.sort_by_key(|e| (upstream(&e.id).is_none(), !e.woff2));
    if items.is_empty() {
        return Err(NETWORK);
    }
    Ok(items)
}
pub fn download(id: &str) -> Result<Vec<u8>> {
    if !safe_id(id) {
        return Err(FORMAT);
    }
    if let Some((asset, digest)) = upstream(id) {
        let bytes = get(&format!("https://github.com/{asset}"), MAX_FONT)?;
        if fingerprint(&bytes) != digest {
            return Err("字体与作者发布的校验值不一致，本次未使用。");
        }
        return Ok(bytes);
    }
    let bytes = get(&format!("{API}/{id}/main.woff2"), 12 * 1024 * 1024)?;
    if !bytes.starts_with(b"wOF2") {
        return Err(FORMAT);
    }
    decode(bytes)
}

pub fn imported(file: &Path) -> Result<Vec<u8>> {
    let size = fs::symlink_metadata(file).map_err(|_| FORMAT)?;
    if !size.is_file() || size.len() > MAX_FONT as u64 {
        return Err(FORMAT);
    }
    let mut bytes = Vec::new();
    fs::File::open(file)
        .map_err(|_| FORMAT)?
        .take(MAX_FONT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| FORMAT)?;
    decode(bytes)
}

fn decode(bytes: Vec<u8>) -> Result<Vec<u8>> {
    if bytes.len() > MAX_FONT {
        return Err(FORMAT);
    }
    if !bytes.starts_with(b"wOF2") {
        return Ok(bytes);
    }
    let size = u32::from_be_bytes(
        bytes
            .get(16..20)
            .ok_or(FORMAT)?
            .try_into()
            .map_err(|_| FORMAT)?,
    ) as usize;
    if !(256..=MAX_FONT).contains(&size) {
        return Err(FORMAT);
    }
    wuff::decompress_woff2(&bytes).map_err(|_| FORMAT)
}

pub fn validate(bytes: &[u8]) -> Result<String> {
    if bytes.len() > MAX_FONT || bytes.starts_with(b"ttcf") {
        return Err(FORMAT);
    }
    let face = ttf_parser::Face::parse(bytes, 0).map_err(|_| FORMAT)?;
    if face.number_of_glyphs() < 2 || face.tables().cmap.is_none() || face.height() <= 0 {
        return Err(FORMAT);
    }
    face.names()
        .into_iter()
        .filter(|n| n.name_id == ttf_parser::name_id::FAMILY)
        .filter_map(|n| n.to_string())
        .find(|s| !s.is_empty() && s.len() < 256 && !s.contains(char::is_control))
        .ok_or(FORMAT)
}

pub fn fingerprint(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
