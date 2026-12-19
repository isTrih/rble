//! The app's own update feed is independent of the voice server selected at login.
//! Only signed, expiring records on the fixed HTTPS origin can name an installer.
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use reqwest::{Client, redirect::Policy};
use ring::signature::{ED25519, UnparsedPublicKey};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, BufReader, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tempfile::NamedTempFile;

const ORIGIN: &str = "https://chat.trih.top:64740/rble-media/media/releases";
const ROOT: &str = include_str!("release-public.txt");
const MAX_INDEX: usize = 32 * 1024;
const MIB: u64 = 1 << 20;
const PLATFORMS: [(&str, &str); 3] = [
    ("windows-x64", "-setup.exe"),
    ("macos-arm64", ".pkg"),
    ("android-arm64", ".apk"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Issue {
    Network,
    Invalid,
    Stale,
    Storage,
}
type Result<T> = std::result::Result<T, Issue>;
impl From<io::Error> for Issue {
    fn from(_: io::Error) -> Self {
        Self::Storage
    }
}
impl From<reqwest::Error> for Issue {
    fn from(_: reqwest::Error) -> Self {
        Self::Network
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    payload: String,
    signature: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u8,
    channel: String,
    issued: u64,
    expires: u64,
    packages: Vec<Package>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    platform: String,
    version: String,
    build: u32,
    full: Artifact,
    deltas: Vec<Delta>,
}
#[derive(Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Artifact {
    file: String,
    size: u64,
    sha256: String,
}
#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Delta {
    format: String,
    from_build: u32,
    base_size: u64,
    base_sha256: String,
    patch: Artifact,
    result: Artifact,
}
#[derive(Clone)]
pub struct Offer {
    name: String,
    build: u32,
    expires: u64,
    folder: &'static str,
    full: Artifact,
    delta: Option<Delta>,
}
fn clock() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Issue::Stale)?
        .as_secs())
}
fn hash_ok(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn verify_file(path: &Path, size: u64, expected: &str) -> Result<()> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(Issue::Invalid);
    }
    let f = fs::File::open(path)?;
    let mut hash = Sha256::new();
    if f.metadata()?.len() != size
        || io::copy(&mut f.take(size + 1), &mut hash)? != size
        || format!("{:x}", hash.finalize()) != expected
    {
        return Err(Issue::Invalid);
    }
    Ok(())
}
impl Artifact {
    fn matches(&self, expected: &str) -> bool {
        self.file == expected && (1..=160 * MIB).contains(&self.size) && hash_ok(&self.sha256)
    }
    fn verify_contents(&self, path: &Path) -> Result<()> {
        verify_file(path, self.size, &self.sha256)
    }
    fn save(&self, temp: NamedTempFile, folder: &Path) -> Result<PathBuf> {
        let dest = folder.join(&self.file);
        temp.as_file().sync_all()?;
        self.verify_contents(temp.path())?;
        temp.persist(&dest).map_err(|_| Issue::Storage)?;
        Ok(dest)
    }
    async fn fetch(
        &self,
        http: &Client,
        group: &str,
        folder: &Path,
        progress: &mut impl FnMut(u8),
    ) -> Result<NamedTempFile> {
        let mut response = http
            .get(format!("{ORIGIN}/{group}/{}", self.file))
            .timeout(Duration::from_secs(600))
            .send()
            .await?
            .error_for_status()?;
        if response.status() != 200
            || response
                .content_length()
                .is_some_and(|len| len != self.size)
        {
            return Err(Issue::Invalid);
        }
        let mut file = NamedTempFile::new_in(folder)?;
        let mut count = 0u64;
        let mut last = 0;
        let mut hash = Sha256::new();
        while let Some(bytes) = response.chunk().await? {
            count += bytes.len() as u64;
            if count > self.size {
                return Err(Issue::Invalid);
            }
            hash.update(&bytes);
            file.write_all(&bytes)?;
            let percent = (count * 100 / self.size) as u8;
            if percent >= last + 5 {
                last = percent;
                progress(percent);
            }
        }
        if count != self.size || format!("{:x}", hash.finalize()) != self.sha256 {
            return Err(Issue::Invalid);
        }
        Ok(file)
    }
}

fn validate(
    bytes: &[u8],
    key: &[u8],
    target: &str,
    running: &str,
    build: u32,
    now: u64,
) -> Result<Option<Offer>> {
    if bytes.len() > MAX_INDEX || key.len() != 32 {
        return Err(Issue::Invalid);
    }
    let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| Issue::Invalid)?;
    let payload = B64.decode(envelope.payload).map_err(|_| Issue::Invalid)?;
    let sig = B64.decode(envelope.signature).map_err(|_| Issue::Invalid)?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(&payload, &sig)
        .map_err(|_| Issue::Invalid)?;
    let m: Manifest = serde_json::from_slice(&payload).map_err(|_| Issue::Invalid)?;
    if m.schema != 2 || m.channel != "preview" || m.packages.len() != PLATFORMS.len() {
        return Err(Issue::Invalid);
    }
    if m.issued > now.saturating_add(900)
        || m.expires <= now
        || m.expires <= m.issued
        || m.expires - m.issued > 121 * 86400
    {
        return Err(Issue::Stale);
    }
    let mut selected = None;
    for (platform, suffix) in PLATFORMS {
        let p = m
            .packages
            .iter()
            .find(|p| p.platform == platform)
            .ok_or(Issue::Invalid)?;
        let v = Version::parse(&p.version).map_err(|_| Issue::Invalid)?;
        let stem = format!("Rble-{v}-{}-{platform}", p.build);
        if p.build == 0
            || !v.build.is_empty()
            || !v.pre.is_empty()
            || p.full.size < MIB
            || !p.full.matches(&format!("{stem}{suffix}"))
            || p.deltas.len() > 4
        {
            return Err(Issue::Invalid);
        }
        for (i, d) in p.deltas.iter().enumerate() {
            let valid_result = match platform {
                "android-arm64" => d.result == p.full,
                "windows-x64" => d.result.matches(&format!("{stem}-update.exe")),
                _ => d.result.matches(&format!("{stem}-update.pkg")),
            };
            if d.format != "zstd-prefix-v1"
                || d.from_build == 0
                || d.from_build >= p.build
                || p.deltas[..i].iter().any(|x| x.from_build == d.from_build)
                || !hash_ok(&d.base_sha256)
                || !(MIB..=96 * MIB).contains(&d.base_size)
                || !d
                    .patch
                    .matches(&format!("{stem}-from-{}.zst", d.from_build))
                || d.patch.size >= p.full.size
                || !valid_result
                || d.result.size < MIB
            {
                return Err(Issue::Invalid);
            }
        }
        if platform == target {
            selected = Some((p, v));
        }
    }
    let (p, v) = selected.ok_or(Issue::Invalid)?;
    let current = Version::parse(running).map_err(|_| Issue::Invalid)?;
    if v < current || p.build < build || (p.build == build && v != current) {
        return Err(Issue::Stale);
    }
    Ok((p.build > build).then(|| Offer {
        name: format!("{v} · 预览版 {}", p.build),
        build: p.build,
        expires: m.expires,
        folder: if target == "android-arm64" {
            "android"
        } else {
            "desktop"
        },
        full: p.full.clone(),
        delta: p.deltas.iter().find(|d| d.from_build == build).cloned(),
    }))
}
fn client() -> Result<Client> {
    Ok(Client::builder()
        .https_only(true)
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(8))
        .read_timeout(Duration::from_secs(35))
        .user_agent("Rble-Update/2")
        .build()?)
}
pub async fn check(target: &str, running: &str, build: u32) -> Result<Option<Offer>> {
    let mut response = client()?
        .get(format!("{ORIGIN}/updates-v2.json"))
        .timeout(Duration::from_secs(18))
        .send()
        .await?
        .error_for_status()?;
    if response.status() != 200 {
        return Err(Issue::Network);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() + chunk.len() > MAX_INDEX {
            return Err(Issue::Invalid);
        }
        bytes.extend_from_slice(&chunk);
    }
    let key = B64.decode(ROOT.trim()).map_err(|_| Issue::Invalid)?;
    validate(&bytes, &key, target, running, build, clock()?)
}

impl Delta {
    fn matches_base(&self, path: &Path) -> bool {
        // Hash before fetching. Do not hold a large dictionary during downloads.
        verify_file(path, self.base_size, &self.base_sha256).is_ok()
    }
    fn base(&self, path: &Path) -> Result<Vec<u8>> {
        // Use the installed executable (desktop) or the installed, signed base
        // APK (Android). No assumption that the user kept the old installer.
        let file = fs::File::open(path)?;
        if !file.metadata()?.is_file() || file.metadata()?.len() != self.base_size {
            return Err(Issue::Invalid);
        }
        let mut bytes = vec![0; self.base_size as usize];
        (&file).read_exact(&mut bytes)?;
        if format!("{:x}", Sha256::digest(&bytes)) != self.base_sha256 {
            return Err(Issue::Invalid);
        }
        Ok(bytes)
    }
    fn apply(&self, base: &[u8], patch: NamedTempFile, folder: &Path) -> Result<PathBuf> {
        let mut output = NamedTempFile::new_in(folder)?;
        let mut decoder =
            zstd::stream::read::Decoder::with_ref_prefix(BufReader::new(patch.reopen()?), base)?;
        decoder.window_log_max(27)?;
        // Never trust a compressed length, even for a signed patch.
        let written = io::copy(&mut decoder.take(self.result.size + 1), &mut output)?;
        if written != self.result.size {
            return Err(Issue::Invalid);
        }
        self.result.save(output, folder)
    }
}
impl Offer {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn expires_at(&self) -> u64 {
        self.expires
    }
    pub fn build(&self) -> u32 {
        self.build
    }
    pub fn file(&self) -> &str {
        &self.full.file
    }
    pub fn sha256(&self) -> &str {
        &self.full.sha256
    }
    pub fn verified(&self, path: &Path) -> Result<()> {
        if self.expires <= clock()? {
            return Err(Issue::Stale);
        }
        self.artifacts()
            .find(|a| path.file_name().and_then(|s| s.to_str()) == Some(&a.file))
            .ok_or(Issue::Invalid)?
            .verify_contents(path)
    }
    fn artifacts(&self) -> impl Iterator<Item = &Artifact> {
        self.delta
            .iter()
            .map(|d| &d.result)
            .chain(std::iter::once(&self.full))
    }
    pub async fn download(
        &self,
        folder: &Path,
        base: Option<&Path>,
        mut progress: impl FnMut(u8),
    ) -> Result<PathBuf> {
        if self.expires <= clock()? {
            return Err(Issue::Stale);
        }
        fs::create_dir_all(folder)?;
        if !fs::symlink_metadata(folder)?.is_dir() {
            return Err(Issue::Storage);
        }
        for asset in self.artifacts() {
            let dest = folder.join(&asset.file);
            if self.verified(&dest).is_ok() {
                return Ok(dest);
            }
        }
        let http = client()?;
        let path = if let (Some(delta), Some(source)) = (&self.delta, base)
            && delta.matches_base(source)
            && let Ok(patch) = delta
                .patch
                .fetch(&http, "patches", folder, &mut progress)
                .await
            && let Ok(bytes) = delta.base(source)
            && let Ok(path) = delta.apply(&bytes, patch, folder)
        {
            path
        } else {
            progress(0);
            let file = self
                .full
                .fetch(&http, self.folder, folder, &mut progress)
                .await?;
            self.full.save(file, folder)?
        };
        self.verified(&path)?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests;
