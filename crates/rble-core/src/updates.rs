//! The app's own update feed is independent of the voice server selected at login.
//! Only signed, expiring records on the fixed HTTPS origin can name an installer.
use rand::Rng;
use rble_protocol::release::{self, Artifact, Channel, Delta, MAX_INDEX, Manifest, ORIGIN};
use reqwest::{Client, redirect::Policy};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, BufReader, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tempfile::NamedTempFile;

// Selected at build time. Neither a community nor a remote theme can opt
// someone into another channel.
pub fn channel() -> Channel {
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
pub fn channel_label() -> &'static str {
    match channel() {
        Channel::Preview => "预览版",
        Channel::Beta => "测试版",
        Channel::Stable => "正式版",
    }
}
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

impl From<release::Issue> for Issue {
    fn from(e: release::Issue) -> Self {
        match e {
            release::Issue::Invalid => Self::Invalid,
            release::Issue::Stale => Self::Stale,
        }
    }
}

#[derive(Clone)]
pub struct Offer {
    name: String,
    required: bool,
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

trait FileArtifact {
    fn verify_contents(&self, path: &Path) -> Result<()>;
    fn save(&self, temp: NamedTempFile, folder: &Path) -> Result<PathBuf>;
    async fn fetch(
        &self,
        http: &Client,
        group: &str,
        folder: &Path,
        progress: &mut impl FnMut(u8),
    ) -> Result<NamedTempFile>;
}
impl FileArtifact for Artifact {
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

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    bucket: u16,
    manifest: Manifest,
}

// Keep an anonymous rollout bucket and the highest signed release seen on
// this device. No account identifier, voice host or device ID goes to S3.
fn remember(folder: &Path, m: &Manifest) -> Result<u16> {
    fs::create_dir_all(folder)?;
    if !fs::symlink_metadata(folder)?.is_dir() {
        return Err(Issue::Storage);
    }
    let path = folder.join(format!("{}.json", m.channel.name()));
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))?;
    lock.try_lock().map_err(|_| Issue::Storage)?;
    let previous = match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Ok(md) if md.is_file() && md.len() <= MAX_INDEX as u64 => {
            let record: Checkpoint =
                serde_json::from_reader(fs::File::open(&path)?.take(MAX_INDEX as u64))
                    .map_err(|_| Issue::Storage)?;
            if record.bucket >= 10_000 || record.manifest.channel != m.channel {
                return Err(Issue::Storage);
            }
            if record.manifest == *m {
                return Ok(record.bucket);
            }
            if !m.follows(&record.manifest) {
                return Err(Issue::Stale);
            }
            Some(record.bucket)
        }
        _ => return Err(Issue::Storage),
    };
    let bucket = previous.unwrap_or_else(|| rand::thread_rng().gen_range(0..10_000));
    let mut temp = NamedTempFile::new_in(folder)?;
    serde_json::to_writer(
        &mut temp,
        &Checkpoint {
            bucket,
            manifest: m.clone(),
        },
    )
    .map_err(|_| Issue::Storage)?;
    temp.as_file().sync_all()?;
    temp.persist(&path).map_err(|_| Issue::Storage)?;
    Ok(bucket)
}

fn select(
    m: &Manifest,
    target: &str,
    running: &str,
    build: u32,
    now: u64,
    bucket: u16,
) -> Result<Option<Offer>> {
    let p = m
        .packages
        .iter()
        .find(|p| p.platform == target)
        .ok_or(Issue::Invalid)?;
    let v = Version::parse(&p.version).map_err(|_| Issue::Invalid)?;
    let required = p.policy.is_some_and(|r| build < r.minimum_build);
    let current = Version::parse(running).map_err(|_| Issue::Invalid)?;
    if v < current || p.build < build || (p.build == build && v != current) {
        return Err(Issue::Stale);
    }

    if p.policy
        .is_some_and(|r| now < r.starts_at || (!required && bucket >= r.rollout_bps))
    {
        return Ok(None);
    }
    Ok((p.build > build).then(|| Offer {
        name: format!(
            "{v} · {} {}{}",
            channel_label(),
            p.build,
            if required { " · 必须更新" } else { "" }
        ),
        required,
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
        .user_agent("Rble-Update/3")
        .build()?)
}
pub async fn check(
    target: &str,
    running: &str,
    build: u32,
    folder: &Path,
) -> Result<Option<Offer>> {
    let mut response = client()?
        .get(channel().url())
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

    let now = clock()?;
    let m = release::official(&bytes, channel(), now)?.manifest;
    let bucket = remember(folder, &m)?;
    select(&m, target, running, build, now, bucket)
}

trait FileDelta {
    fn matches_base(&self, path: &Path) -> bool;
    fn base(&self, path: &Path) -> Result<Vec<u8>>;
    fn apply(&self, base: &[u8], patch: NamedTempFile, folder: &Path) -> Result<PathBuf>;
}
impl FileDelta for Delta {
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
    pub fn required(&self) -> bool {
        self.required
    }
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
