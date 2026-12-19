//! Per-account disk cache. Ask the service for authorized metadata before a
//! read, including on a cache hit. No user-supplied URL is fetched implicitly.
use super::{MIB, decode, fit, invalid};
use crate::files::{Private, Transfer};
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
use tempfile::{NamedTempFile, TempDir};
use tokio::io::{AsyncWrite, AsyncWriteExt};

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

/// The UI only receives a path to a verified, bounded local file. The session
/// retains ownership until the viewer closes, the user navigates or signs out.
pub struct Opened {
    _directory: TempDir,
    pub path: PathBuf,
    pub video: bool,
}
enum Origin {
    Public(Url),
    Private { id: i64, kind: &'static str },
}
fn origin(base: &Url, key: &str, kind: &'static str, id: Option<i64>) -> Result<Origin> {
    if let Some(rest) = key.strip_prefix("private/") {
        // Apply the same exact object-name rules. Never fetch a private key
        // at the public origin or construct a URL from the download label.
        object_url(base, &format!("media/{rest}"), kind)?;
        Ok(Origin::Private {
            id: id.ok_or(Error::Protocol)?,
            kind,
        })
    } else {
        object_url(base, key, kind).map(Origin::Public)
    }
}

fn primary_extension(meta: &FileMeta, video: bool) -> Result<&'static str> {
    if !(1..=8192).contains(&meta.width)
        || !(1..=8192).contains(&meta.height)
        || u64::from(meta.width) * u64::from(meta.height) > 40_000_000
        || !(1..=(if video { 256 } else { 24 }) * MIB).contains(&meta.bytes)
        || meta.sha256.len() != 64
        || !meta
            .sha256
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || meta.duration_ms > 3_600_000
        || (meta.duration_ms > 0) != video
    {
        return Err(invalid());
    }
    match (video, meta.mime.as_str()) {
        (true, "video/mp4") => Ok("mp4"),
        (true, "video/webm") => Ok("webm"),
        (false, "image/jpeg" | "image/png" | "image/webp") => Ok("image"),
        _ => Err(invalid()),
    }
}

fn verify_primary(directory: TempDir, path: PathBuf, meta: FileMeta, ext: &str) -> Result<Opened> {
    use std::io::{BufReader, Read};
    let path = match ext {
        "mp4" => super::video::frontload(&path, directory.path())?,
        "webm" => {
            let mut header = [0; 4];
            fs::File::open(&path)?.read_exact(&mut header)?;
            if header != [0x1a, 0x45, 0xdf, 0xa3] {
                return Err(invalid());
            }
            path
        }
        "image" => {
            let image = decode(BufReader::new(fs::File::open(&path)?), Some(&meta))?;
            // Give all platform renderers the same oriented, metadata-free
            // surface. A single viewer texture will not exceed 16 MiB.
            let image = if image.width().max(image.height()) > 2048 {
                fit(&image, 2048)
            } else {
                image
            };
            let verified = directory.path().join("view.png");
            image
                .save_with_format(&verified, ImageFormat::Png)
                .map_err(|_| Error::Cache)?;
            fs::remove_file(path)?;
            verified
        }
        _ => return Err(invalid()),
    };
    Ok(Opened {
        _directory: directory,
        path,
        video: ext != "image",
    })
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

    async fn source(&self, session: &Session, preview: Preview) -> Result<(Origin, FileMeta)> {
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
        let id = match preview {
            Preview::Avatar(_) => None,
            Preview::Image(id) | Preview::Video(id) => Some(id),
        };
        Ok((origin(&self.base, &key, kind, id)?, metadata))
    }

    pub async fn preview(&self, session: &Session, preview: Preview) -> Result<PathBuf> {
        let (source, meta) = self.source(session, preview).await?;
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
        let mut raw = Vec::with_capacity(meta.bytes as usize);
        self.fetch(session, source, &meta, &mut raw, None).await?;
        let target = file.clone();
        tokio::task::spawn_blocking(move || publish(&target, &meta, raw, edge))
            .await
            .map_err(|_| Error::Cache)??;
        Ok(file)
    }

    async fn fetch(
        &self,
        session: &Session,
        source: Origin,
        meta: &FileMeta,
        out: &mut (impl AsyncWrite + Unpin),
        progress: Option<&Transfer>,
    ) -> Result<()> {
        let mut hash = Sha256::new();
        let mut received = 0_u64;
        match source {
            Origin::Private { id, kind } => {
                let object = Private {
                    route: &format!("media/{id}/parts/{kind}"),
                    kind,
                    bytes: meta.bytes,
                    sha256: &meta.sha256,
                };
                while received < meta.bytes {
                    let chunk = object
                        .read(session, &self.client, received, progress)
                        .await?;
                    out.write_all(&chunk).await?;
                    hash.update(&chunk);
                    received += chunk.len() as u64;
                }
            }
            Origin::Public(url) => {
                let mut response = self.client.get(url).send().await?;
                if response.status() != reqwest::StatusCode::OK
                    || response.content_length().is_some_and(|n| n != meta.bytes)
                    || response
                        .headers()
                        .contains_key(reqwest::header::CONTENT_ENCODING)
                {
                    return Err(Error::Protocol);
                }
                while let Some(chunk) = response.chunk().await? {
                    if received + chunk.len() as u64 > meta.bytes {
                        return Err(invalid());
                    }
                    for part in chunk.chunks(8192) {
                        session.traffic.pace(part.len()).await;
                        out.write_all(part).await?;
                        hash.update(part);
                        received += part.len() as u64;
                    }
                    if let Some(t) = progress {
                        t.progress(received, meta.bytes);
                    }
                }
            }
        }
        if received != meta.bytes || format!("{:x}", hash.finalize()) != meta.sha256 {
            return Err(invalid());
        }
        out.flush().await?;
        Ok(())
    }

    /// Only a deliberate action fetches the primary. The owner of this future
    /// can drop it at any await point to cancel and erase the partial file.
    pub async fn open(&self, session: &Session, id: i64, progress: &Transfer) -> Result<Opened> {
        let media = session.media(id).await?;
        if !matches!(media.purpose, Purpose::Image | Purpose::Video)
            || public_url(&media.public_base_url)? != self.base
        {
            return Err(Error::Protocol);
        }
        let object = media
            .objects
            .into_iter()
            .find(|o| o.kind == "primary")
            .ok_or(Error::Protocol)?;
        let source = origin(&self.base, &object.key, "primary", Some(id))?;
        let ext = primary_extension(&object.metadata, media.purpose == Purpose::Video)?;
        let parent = self.directory.join("views");
        let temp = tokio::task::spawn_blocking(move || {
            fs::create_dir_all(&parent)?;
            tempfile::Builder::new().prefix("view-").tempdir_in(parent)
        })
        .await
        .map_err(|_| Error::Cache)??;
        let path = temp.path().join(format!("primary.{ext}"));
        let mut output =
            tokio::io::BufWriter::with_capacity(64 * 1024, tokio::fs::File::create(&path).await?);
        self.fetch(
            session,
            source,
            &object.metadata,
            &mut output,
            Some(progress),
        )
        .await?;
        drop(output);
        // A transfer may outlive a membership or the referencing message.
        let current = session.media(id).await?;
        if current.purpose != media.purpose
            || !current.objects.iter().any(|v| {
                v.kind == "primary" && v.key == object.key && v.metadata == object.metadata
            })
        {
            return Err(Error::Protocol);
        }
        tokio::task::spawn_blocking(move || verify_primary(temp, path, object.metadata, ext))
            .await
            .map_err(|_| Error::Cache)?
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
