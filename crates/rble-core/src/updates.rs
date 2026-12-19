//! Download only an authenticated desktop installer. Neither server settings
//! nor mirror responses can change the trust root, file name or release tag.
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use reqwest::{Client, redirect::Policy};
use ring::signature::{ED25519, UnparsedPublicKey};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tempfile::NamedTempFile;

const INDEX: &str = "https://istrih.github.io/rble-docs/desktop-v1.json";
const ROOT: &str = include_str!("release-public.txt");
const MAX_BYTES: u64 = 160 * 1024 * 1024;
const MAX_INDEX: usize = 16 * 1024;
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
    release: String,
    version: String,
    build: u32,
    issued: u64,
    expires: u64,
    assets: Vec<Asset>,
}
#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Asset {
    platform: String,
    file: String,
    size: u64,
    sha256: String,
}

#[derive(Clone)]
pub struct Offer {
    name: String,
    release: String,
    expires: u64,
    asset: Asset,
}
fn clock() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Issue::Stale)?
        .as_secs())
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
    let v = Version::parse(&m.version).map_err(|_| Issue::Invalid)?;
    let current = Version::parse(running).map_err(|_| Issue::Invalid)?;
    if m.schema != 1
        || m.channel != "preview"
        || !v.build.is_empty()
        || !v.pre.is_empty()
        || m.build == 0
        || m.release != format!("desktop-v{v}-preview.{}", m.build)
        || m.assets.len() != 2
    {
        return Err(Issue::Invalid);
    }
    if m.issued > now.saturating_add(900)
        || m.expires <= now
        || m.expires <= m.issued
        || m.expires - m.issued > 121 * 86400
        || m.build < build
        || v < current
        || (m.build == build && v != current)
    {
        return Err(Issue::Stale);
    }
    let mut selected = None;
    for (platform, suffix) in [("windows-x64", "-setup.exe"), ("macos-arm64", ".pkg")] {
        let a = m
            .assets
            .iter()
            .find(|a| a.platform == platform)
            .ok_or(Issue::Invalid)?;
        if a.file != format!("Rble-{v}-{}-{platform}{suffix}", m.build)
            || !(1024 * 1024..=MAX_BYTES).contains(&a.size)
            || a.sha256.len() != 64
            || !a
                .sha256
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            return Err(Issue::Invalid);
        }
        if platform == target {
            selected = Some(a.clone());
        }
    }
    let asset = selected.ok_or(Issue::Invalid)?;
    Ok((m.build > build).then(|| Offer {
        name: format!("{v} · 预览版 {}", m.build),
        release: m.release,
        expires: m.expires,
        asset,
    }))
}

fn client() -> Result<Client> {
    Ok(Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(8))
        .redirect(Policy::limited(5))
        .user_agent("Rble-Update/1")
        .build()?)
}

pub async fn check(target: &str, running: &str, build: u32) -> Result<Option<Offer>> {
    let mut response = client()?
        .get(INDEX)
        .timeout(Duration::from_secs(16))
        .send()
        .await?
        .error_for_status()?;
    let mut json = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if json.len() + chunk.len() > MAX_INDEX {
            return Err(Issue::Invalid);
        }
        json.extend_from_slice(&chunk);
    }
    let key = B64.decode(ROOT.trim()).map_err(|_| Issue::Invalid)?;
    validate(&json, &key, target, running, build, clock()?)
}

impl Offer {
    pub fn name(&self) -> &str {
        &self.name
    }
    fn urls(&self) -> [String; 2] {
        let url = format!(
            "https://github.com/isTrih/rble/releases/download/{}/{}",
            self.release, self.asset.file
        );
        [format!("https://all.hlmirror.com/{url}"), url]
    }
    pub fn verified(&self, path: &Path) -> Result<()> {
        if self.expires <= clock()? {
            return Err(Issue::Stale);
        }
        let meta = fs::symlink_metadata(path)?;
        if !meta.is_file()
            || meta.len() != self.asset.size
            || path.file_name().and_then(|n| n.to_str()) != Some(&self.asset.file)
        {
            return Err(Issue::Invalid);
        }
        let mut file = fs::File::open(path)?;
        let mut hash = Sha256::new();
        io::copy(&mut file, &mut hash)?;
        if format!("{:x}", hash.finalize()) != self.asset.sha256 {
            return Err(Issue::Invalid);
        }
        Ok(())
    }
    pub async fn download(&self, folder: &Path, mut progress: impl FnMut(u8)) -> Result<PathBuf> {
        if self.expires <= clock()? {
            return Err(Issue::Stale);
        }
        fs::create_dir_all(folder)?;
        let dest = folder.join(&self.asset.file);
        if self.verified(&dest).is_ok() {
            return Ok(dest);
        }
        let http = client()?;
        let mut last = Issue::Network;
        for url in self.urls() {
            match self.fetch(&http, &url, folder, &mut progress).await {
                Ok(file) => {
                    file.as_file().sync_all()?;
                    file.persist(&dest).map_err(|_| Issue::Storage)?;
                    self.verified(&dest)?;
                    return Ok(dest);
                }
                Err(e @ (Issue::Network | Issue::Invalid)) => last = e,
                Err(e) => return Err(e),
            }
        }
        Err(last)
    }
    async fn fetch(
        &self,
        client: &Client,
        url: &str,
        folder: &Path,
        progress: &mut impl FnMut(u8),
    ) -> Result<NamedTempFile> {
        let mut response = client
            .get(url)
            .timeout(Duration::from_secs(300))
            .send()
            .await?
            .error_for_status()?;
        if response.status() != 200
            || response
                .content_length()
                .is_some_and(|n| n != self.asset.size)
        {
            return Err(Issue::Invalid);
        }
        let mut file = NamedTempFile::new_in(folder)?;
        let mut count = 0u64;
        let mut previous = 0;
        let mut hash = Sha256::new();
        while let Some(chunk) = response.chunk().await? {
            count += chunk.len() as u64;
            if count > self.asset.size {
                return Err(Issue::Invalid);
            }
            hash.update(&chunk);
            file.write_all(&chunk)?;
            let percent = (100 * count / self.asset.size) as u8;
            if percent >= previous + 5 {
                previous = percent;
                progress(percent);
            }
        }
        if count != self.asset.size || format!("{:x}", hash.finalize()) != self.asset.sha256 {
            return Err(Issue::Invalid);
        }
        Ok(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::{
        rand::SystemRandom,
        signature::{Ed25519KeyPair, KeyPair},
    };
    use serde_json::json;
    #[tokio::test]
    async fn verifies_exact_bytes_arch_time_build_and_local_contents() {
        let pair = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let signer = Ed25519KeyPair::from_pkcs8(pair.as_ref()).unwrap();
        let dummy = vec![0; 1024 * 1024];
        let digest = format!("{:x}", Sha256::digest(&dummy));
        let now = clock().unwrap();
        let m = json!({"schema":1,"channel":"preview","release":"desktop-v0.1.0-preview.3","version":"0.1.0",
         "build":3,"issued":now,"expires":now+8000,"assets":[
            {"platform":"windows-x64","file":"Rble-0.1.0-3-windows-x64-setup.exe","size":dummy.len(),"sha256":digest},
            {"platform":"macos-arm64","file":"Rble-0.1.0-3-macos-arm64.pkg","size":dummy.len(),"sha256":digest}]});
        let encode = |msg: &serde_json::Value| {
            let bytes = serde_json::to_vec(msg).unwrap();
            serde_json::to_vec(&json!({"payload":B64.encode(&bytes),"signature":B64.encode(signer.sign(&bytes).as_ref())})).unwrap()
        };
        let inspect = |bytes: &[u8], build, now| {
            validate(
                bytes,
                signer.public_key().as_ref(),
                "windows-x64",
                "0.1.0",
                build,
                now,
            )
        };
        let bytes = encode(&m);
        let offer = inspect(&bytes, 2, now).unwrap().unwrap();
        assert!(
            offer.urls()[0].starts_with("https://all.hlmirror.com/https://github.com/isTrih/rble/")
        );
        assert!(inspect(&bytes, 3, now).unwrap().is_none());
        assert!(matches!(inspect(&bytes, 4, now), Err(Issue::Stale)));
        assert!(matches!(inspect(&bytes, 2, now + 8100), Err(Issue::Stale)));
        let mut tampered = bytes.clone();
        tampered[18] ^= 1;
        assert!(inspect(&tampered, 2, now).is_err());
        let mut bogus = m;
        bogus["assets"][0]["file"] = json!("../setup.exe");
        assert!(inspect(&encode(&bogus), 2, now).is_err());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(&offer.asset.file);
        fs::write(&path, &dummy).unwrap();
        offer.verified(&path).unwrap();
        let saved = offer
            .download(dir.path(), |_| panic!("already verified on disk"))
            .await
            .unwrap();
        assert_eq!(saved, path);
        fs::write(&path, vec![1; dummy.len()]).unwrap();
        assert_eq!(offer.verified(&path), Err(Issue::Invalid));
        assert_eq!(B64.decode(ROOT.trim()).unwrap().len(), 32);
    }

    // Opt-in post-publication check. Only use public endpoints and disposable
    // files. Do not invoke either installer or touch the user's update cache.
    #[tokio::test]
    #[ignore = "requires a published desktop preview and network access"]
    async fn published_installers_match_trusted_index() {
        for platform in ["windows-x64", "macos-arm64"] {
            let offer = check(platform, "0.0.0", 0).await.unwrap().unwrap();
            let folder = tempfile::tempdir().unwrap();
            let path = offer.download(folder.path(), |_| {}).await.unwrap();
            offer.verified(&path).unwrap();
            println!("{platform} verified {}", offer.name());
        }
    }
}
