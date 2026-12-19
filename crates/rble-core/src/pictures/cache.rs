//! Per-account disk cache. Ask the service for authorized metadata before a
//! read, including on a cache hit. No user-supplied URL is fetched implicitly.
use super::{MIB, decode, fit, invalid};
use crate::{
    Error, Result, Session,
    upload::{FileMeta, Purpose},
};
use image::{GenericImageView, ImageFormat};
use reqwest::{Client, Url, redirect::Policy};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use tempfile::NamedTempFile;

const PREVIEW_BUDGET: u64 = 128 * MIB;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Deserialize, Serialize)]
#[serde(
    rename_all = "snake_case",
    tag = "kind",
    content = "id",
    deny_unknown_fields
)]
pub enum Preview {
    Avatar(i64),
    Image(i64),
    Video(i64),
}

#[derive(Clone)]
pub struct PreviewStore {
    directory: PathBuf,
    client: Client,
    base: Url,
}

fn public_url(base: &str) -> Result<Url> {
    let mut url = Url::parse(base).map_err(|_| Error::Protocol)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
        || base.contains(['@', '\\'])
        || base.len() > 2048
    {
        return Err(Error::Protocol);
    }
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    Ok(url)
}
fn object_url(base: &Url, key: &str, kind: &str) -> Result<Url> {
    let mut segments = key.split('/');
    if segments.next() != Some("media")
        || !segments.next().is_some_and(|s| {
            (24..=128).contains(&s.len())
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
        })
        || segments.next() != Some(kind)
        || segments.next().is_some()
    {
        return Err(Error::Protocol);
    }
    base.join(key).map_err(|_| Error::Protocol)
}
fn validate_meta(file: &FileMeta, avatar: bool) -> Result<()> {
    let limit = if avatar { 4 } else { 2 };
    if !(1..=limit * MIB).contains(&file.bytes)
        || !(1..=2048).contains(&file.width)
        || !(1..=2048).contains(&file.height)
        || file.duration_ms != 0
        || file.sha256.len() != 64
        || !file
            .sha256
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        || !matches!(
            file.mime.as_str(),
            "image/webp" | "image/png" | "image/jpeg"
        )
    {
        return Err(invalid());
    }
    Ok(())
}
fn prune(directory: &Path, keep: &Path, budget: u64) -> Result<()> {
    let mut files = Vec::new();
    let mut size = 0;
    for e in fs::read_dir(directory)?.flatten() {
        let path = e.path();
        if path.extension().is_none_or(|s| s != "png") || !e.file_type()?.is_file() {
            continue;
        }
        let Ok(info) = e.metadata() else { continue };
        size += info.len();
        if path != keep {
            files.push((
                info.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                info.len(),
                path,
            ));
        }
    }
    files.sort_unstable();
    for (_, len, path) in files {
        if size <= budget {
            break;
        }
        if fs::remove_file(path).is_ok() {
            size = size.saturating_sub(len);
        }
    }
    Ok(())
}

fn publish(path: &Path, meta: &FileMeta, raw: Vec<u8>, edge: u32) -> Result<()> {
    if meta.bytes != raw.len() as u64 || format!("{:x}", Sha256::digest(&raw)) != meta.sha256 {
        return Err(invalid());
    }
    let image = decode(Cursor::new(raw), Some(meta))?;
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 {
        return Err(invalid());
    }
    let image = fit(&image, edge);
    let directory = path.parent().ok_or(Error::Cache)?;
    fs::create_dir_all(directory).map_err(|_| Error::Cache)?;
    let mut temp = NamedTempFile::new_in(directory).map_err(|_| Error::Cache)?;
    image
        .write_to(temp.as_file_mut(), ImageFormat::Png)
        .map_err(|_| Error::Cache)?;
    temp.persist(path).map_err(|_| Error::Cache)?;
    prune(directory, path, PREVIEW_BUDGET)
}

impl PreviewStore {
    pub fn new(root: &Path, session: &Session, base: &str) -> Result<Self> {
        let namespace = format!(
            "{:x}",
            Sha256::digest(format!("{}:{}", session.server().host(), session.user.id))
        );
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .read_timeout(Duration::from_secs(20))
            .build()?;
        Ok(Self {
            directory: root.join("previews").join(namespace),
            client,
            base: public_url(base)?,
        })
    }

    async fn source(&self, session: &Session, preview: Preview) -> Result<(Url, FileMeta)> {
        let (key, kind, metadata) = match preview {
            Preview::Avatar(id) => {
                let asset = session.asset(id).await?;
                let key = asset.asset["static_key"]
                    .as_str()
                    .ok_or(Error::Protocol)?
                    .to_owned();
                (key, "primary", asset.static_file.ok_or(Error::Protocol)?)
            }
            Preview::Image(id) | Preview::Video(id) => {
                let media = session.media(id).await?;
                let (purpose, kind) = if matches!(preview, Preview::Image(_)) {
                    (Purpose::Image, "thumbnail")
                } else {
                    (Purpose::Video, "poster")
                };
                if media.purpose != purpose || public_url(&media.public_base_url)? != self.base {
                    return Err(Error::Protocol);
                }
                let part = media
                    .objects
                    .into_iter()
                    .find(|v| v.kind == kind)
                    .ok_or(Error::Protocol)?;
                (part.key, kind, part.metadata)
            }
        };
        validate_meta(&metadata, matches!(preview, Preview::Avatar(_)))?;
        Ok((object_url(&self.base, &key, kind)?, metadata))
    }

    pub async fn preview(&self, session: &Session, preview: Preview) -> Result<PathBuf> {
        let (url, meta) = self.source(session, preview).await?;
        let edge = if matches!(preview, Preview::Avatar(_)) {
            160
        } else {
            640
        };
        let file = self.directory.join(format!("{}-{edge}.png", meta.sha256));
        let target = file.clone();
        if tokio::task::spawn_blocking(move || {
            fs::symlink_metadata(&target)
                .is_ok_and(|m| m.is_file() && (1..=2 * MIB).contains(&m.len()))
                && fs::File::options()
                    .write(true)
                    .open(&target)
                    .is_ok_and(|f| f.set_modified(SystemTime::now()).is_ok())
        })
        .await
        .unwrap_or(false)
        {
            return Ok(file);
        }
        let mut response = self.client.get(url).send().await?;
        if response.status() != reqwest::StatusCode::OK
            || response.content_length().is_some_and(|n| n != meta.bytes)
        {
            return Err(Error::Protocol);
        }
        let mut raw = Vec::with_capacity(meta.bytes as usize);
        while let Some(chunk) = response.chunk().await? {
            if raw.len() + chunk.len() > meta.bytes as usize {
                return Err(invalid());
            }
            session.traffic.pace(chunk.len()).await;
            raw.extend_from_slice(&chunk);
        }
        let target = file.clone();
        tokio::task::spawn_blocking(move || publish(&target, &meta, raw, edge))
            .await
            .map_err(|_| Error::Cache)??;
        Ok(file)
    }

    /// Explicit user action only. The browser/system player receives a public
    /// object URL without credentials, never a pre-signed upload capability.
    pub async fn open_url(&self, session: &Session, id: i64) -> Result<Url> {
        let media = session.media(id).await?;
        if !matches!(media.purpose, Purpose::Image | Purpose::Video)
            || public_url(&media.public_base_url)? != self.base
        {
            return Err(Error::Protocol);
        }
        let object = media
            .objects
            .iter()
            .find(|o| o.kind == "primary")
            .ok_or(Error::Protocol)?;
        object_url(&self.base, &object.key, "primary")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_joins_external_or_staging_uris_to_a_cdn_origin() {
        let base = public_url("https://cdn.invalid/community").unwrap();
        let key = "media/0123456789abcdef01234567/thumbnail";
        assert_eq!(
            object_url(&base, key, "thumbnail").unwrap().as_str(),
            format!("{base}{key}")
        );
        for bad in [
            "//other.invalid",
            "http://other.invalid",
            "incoming/id/file",
            "media/../../a",
            "media/a%2fb/thumbnail",
            "media/0123456789abcdef01234567/poster",
            "media/0123456789abcdef01234567/thumbnail?auth=x",
        ] {
            assert!(object_url(&base, bad, "thumbnail").is_err());
        }
        for bad in [
            "file:///tmp/test",
            "https://name@cdn.invalid",
            "https://cdn.invalid?q=1",
        ] {
            assert!(public_url(bad).is_err());
        }
    }
    #[test]
    fn verify_before_decoding_and_bound_disk_storage() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("current.png");
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(32, 16)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        let raw = bytes.into_inner();
        let mut meta = FileMeta {
            mime: "image/png".into(),
            bytes: raw.len() as u64,
            sha256: format!("{:x}", Sha256::digest(&raw)),
            width: 32,
            height: 16,
            duration_ms: 0,
        };
        let mut corrupt = raw.clone();
        corrupt[10] ^= 1;
        assert!(publish(&file, &meta, corrupt, 16).is_err());
        assert!(!file.exists());
        meta.width = 16;
        assert!(publish(&file, &meta, raw.clone(), 16).is_err());
        meta.width = 32;
        publish(&file, &meta, raw, 16).unwrap();
        assert_eq!(image::image_dimensions(&file).unwrap(), (16, 8));
        let old = temp.path().join("old.png");
        fs::write(&old, [0; 200]).unwrap();
        prune(temp.path(), &file, fs::metadata(&file).unwrap().len()).unwrap();
        assert!(!old.exists() && file.exists());
        meta.sha256 = "../bad".into();
        assert!(validate_meta(&meta, true).is_err());
    }
}
