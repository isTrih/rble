//! Per-account disk cache. Ask the service for authorized metadata before a
//! read, including on a cache hit. No user-supplied URL is fetched implicitly.
mod decoration;
pub use decoration::{Artwork, Decoration, DecorationKey};
mod motion;
mod resources;
pub(super) use motion::animation_frames;
pub use resources::{ResourceFeed, ResourcePack};
mod view;
use super::{MIB, decode, fit, invalid};
use crate::files::{Private, Transfer};
use crate::{
    Error, Result, Session,
    upload::{FileMeta, Purpose},
};
use image::{GenericImageView, ImageFormat};
pub use motion::Motion;
use reqwest::{Client, Url, redirect::Policy};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, Weak},
    time::Duration,
};
use tempfile::NamedTempFile;
use tokio::{
    io::{AsyncWrite, AsyncWriteExt},
    sync::Mutex as Gate,
};
use view::View;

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
    server: crate::ServerAddress,
    account: i64,
    client: Client,
    base: Url,
}

// Independent views can resolve the same bytes through different media IDs.
// Serialize only a single cache path, never network or disk work under the
// registry lock. Weak entries live at most until the next access.
fn download_gate(file: &Path) -> Arc<Gate<()>> {
    type Registry = Mutex<HashMap<PathBuf, Weak<Gate<()>>>>;
    static ACTIVE: LazyLock<Registry> = LazyLock::new(Registry::default);
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    active.retain(|_, gate| gate.strong_count() != 0);
    if let Some(gate) = active.get(file).and_then(Weak::upgrade) {
        return gate;
    }
    let gate = Arc::new(Gate::new(()));
    active.insert(file.to_owned(), Arc::downgrade(&gate));
    gate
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
// Never let cleanup or a write traverse a link under the application's data directory.
fn ensure_directory(dir: &Path, create: bool) -> Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if create {
                fs::create_dir_all(dir)?;
                if !fs::symlink_metadata(dir)?.is_dir() {
                    return Err(Error::Cache);
                }
            }
            Ok(())
        }
        _ => Err(Error::Cache),
    }
}

fn ensure_account(directory: &Path, create: bool) -> Result<()> {
    ensure_directory(directory.parent().ok_or(Error::Cache)?, create)?;
    ensure_directory(directory, create)
}

// Cache eviction belongs to the member. Only touch files whose exact names
// could have been produced by this cache, never active views or exports.
fn cache_bytes(directory: &Path, clear: bool) -> Result<u64> {
    ensure_account(directory, false)?;
    if clear {
        view::reclaim(&directory.join("views"));
    }
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(_) => return Err(Error::Cache),
    };
    let mut bytes = 0u64;
    for e in entries {
        let e = e?;
        let name = e.file_name();
        let Some((hash, suffix)) = name.to_str().and_then(|s| s.split_at_checked(64)) else {
            continue;
        };
        if !matches!(
            suffix,
            "-160.png"
                | "-640.png"
                | "-256.png"
                | "-1280.png"
                | "-motion.png"
                | "-motion.json"
                | ".media"
        ) || !hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            || !e.file_type()?.is_file()
        {
            continue;
        }
        if clear && fs::remove_file(e.path()).is_ok() {
            continue;
        }
        if let Ok(info) = e.metadata() {
            bytes = bytes.saturating_add(info.len());
        }
    }
    Ok(bytes)
}

// Retain the compressed, hash-verified source. A viewer holds its own link,
// so clearing the cache never invalidates a movie that is already playing.
fn reuse(path: &Path, target: &Path, meta: &FileMeta) -> bool {
    if !fs::symlink_metadata(path).is_ok_and(|info| info.is_file() && info.len() == meta.bytes) {
        return false;
    }
    if fs::hard_link(path, target)
        .or_else(|_| fs::copy(path, target).map(|_| ()))
        .is_err()
    {
        let _ = fs::remove_file(target);
        return false;
    }
    let mut hash = Sha256::new();
    let valid = fs::symlink_metadata(target).is_ok_and(|info| info.is_file())
        && fs::File::open(target)
            .and_then(|f| std::io::copy(&mut std::io::Read::take(f, meta.bytes + 1), &mut hash))
            .is_ok_and(|n| n == meta.bytes && format!("{:x}", hash.finalize()) == meta.sha256);
    if !valid {
        let _ = fs::remove_file(target);
        let _ = fs::remove_file(path);
    }
    valid
}

fn retain(source: &Path, dest: &Path) {
    if fs::hard_link(source, dest).is_ok() {
        return;
    }
    // Filesystems without hard links still get atomic publication.
    copy_to_cache(source, dest);
}

// System encoders may return a caller-owned video path. Keep an independent
// file so edits to the export cannot mutate a cached or currently playing copy.
fn copy_to_cache(source: &Path, dest: &Path) {
    let Some(dir) = dest.parent() else { return };
    if fs::symlink_metadata(source).is_ok_and(|m| m.is_file())
        && let Ok(temp) = NamedTempFile::new_in(dir)
        && fs::copy(source, temp.path()).is_ok()
    {
        let _ = temp.persist(dest);
    }
}

fn read_bytes(path: &Path, meta: &FileMeta) -> Result<Vec<u8>> {
    use std::io::Read;
    let info = fs::symlink_metadata(path)?;
    if !info.is_file() || info.len() != meta.bytes {
        return Err(invalid());
    }
    let mut raw = Vec::with_capacity(meta.bytes as usize);
    fs::File::open(path)?
        .take(meta.bytes + 1)
        .read_to_end(&mut raw)?;
    Ok(raw)
}

// An encoded visual can back a theme, an ornament and a signed resource.
// Keep a single original beside its derived stills and sprite sheet.
fn save_visual(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut file = NamedTempFile::new_in(path.parent().ok_or(Error::Cache)?)?;
    file.write_all(bytes)?;
    file.persist(path).map_err(|_| Error::Cache)?;
    Ok(())
}

fn verified_visual(target: &Path, meta: &FileMeta) -> Option<Vec<u8>> {
    read_bytes(target, meta).ok().filter(|raw| valid(raw, meta))
}

fn valid(bytes: &[u8], info: &FileMeta) -> bool {
    bytes.len() as u64 == info.bytes && format!("{:x}", Sha256::digest(bytes)) == info.sha256
}

fn cached_picture(file: &Path, source: Option<&Path>, meta: &FileMeta, edge: u32) -> Result<bool> {
    ensure_account(file.parent().ok_or(Error::Cache)?, false)?;
    if fs::symlink_metadata(file).is_ok_and(|m| {
        m.is_file() && (1..=(if edge > 640 { 8 } else { 2 }) * MIB).contains(&m.len())
    }) && image::image_dimensions(file)
        .is_ok_and(|(w, h)| (1..=edge).contains(&w) && (1..=edge).contains(&h))
    {
        return Ok(true);
    }
    if let Some(saved) = source
        && let Ok(raw) = read_bytes(saved, meta)
    {
        match publish(file, meta, raw, edge) {
            Ok(()) => return Ok(true),
            Err(Error::Cache) => return Err(Error::Cache),
            Err(_) => {}
        }
    }
    Ok(false)
}

fn publish(path: &Path, meta: &FileMeta, raw: impl AsRef<[u8]>, edge: u32) -> Result<()> {
    let raw = raw.as_ref();
    if !valid(raw, meta) {
        return Err(invalid());
    }
    let image = decode(Cursor::new(raw), Some(meta))?;
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 {
        return Err(invalid());
    }
    let image = fit(image, edge);
    let directory = path.parent().ok_or(Error::Cache)?;
    ensure_account(directory, true)?;
    let mut temp = NamedTempFile::new_in(directory).map_err(|_| Error::Cache)?;
    image
        .write_to(temp.as_file_mut(), ImageFormat::Png)
        .map_err(|_| Error::Cache)?;
    temp.persist(path).map_err(|_| Error::Cache)?;
    Ok(())
}

/// The UI only receives a path to a verified, bounded local file. The session
/// retains ownership until the viewer closes, the user navigates or signs out.
pub struct Opened {
    _directory: View,
    pub path: PathBuf,
    pub video: bool,
    /// True when the verified primary was already present on this device.
    pub cached: bool,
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

fn verify_primary(
    directory: View,
    path: PathBuf,
    meta: FileMeta,
    ext: &str,
    cached: bool,
) -> Result<Opened> {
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
            let image = fit(image, 2048);
            let verified = directory.path().join("view.png");
            image
                .save_with_format(&verified, ImageFormat::Png)
                .map_err(|_| Error::Cache)?;
            verified
        }
        _ => return Err(invalid()),
    };
    Ok(Opened {
        _directory: directory,
        path,
        video: ext != "image",
        cached,
    })
}

fn account_directory(root: &Path, session: &Session) -> PathBuf {
    let namespace = format!(
        "{:x}",
        Sha256::digest(format!("{}:{}", session.server().host(), session.user.id))
    );
    root.join("previews").join(namespace)
}

impl Session {
    /// Count or clear only this member's on-disk media. This operation is
    /// independent of the current S3 configuration. Run it on a file worker.
    pub fn media_cache_bytes(&self, root: &Path, clear: bool) -> Result<u64> {
        cache_bytes(&account_directory(root, self), clear)
    }

    /// Opt a media worker into reusing its own confirmed encodes. The
    /// caller supplies the application directory, never a server path.
    pub fn with_upload_cache(mut self, root: &Path) -> Self {
        self.upload_cache = Some(std::sync::Arc::new(account_directory(root, &self)));
        self
    }

    pub(super) async fn upload_prepared(
        &self,
        purpose: Purpose,
        channel: Option<String>,
        primary: super::Encoded,
        variant: Option<super::Encoded>,
    ) -> Result<super::Media> {
        let main = primary.path.clone();
        let preview = variant.as_ref().map(|v| v.path.clone());
        // upload() verifies the confirmed (or deduplicated) metadata against
        // both local digests. Never populate the cache from an unconfirmed PUT.
        let media = self.upload(purpose, channel, primary, variant).await?;
        if let Some(directory) = self.upload_cache.clone() {
            let parts = media.objects.clone();
            // A full disk or cache failure must not turn a successful upload
            // into an error or cause the member to send a duplicate.
            let _ = tokio::task::spawn_blocking(move || {
                seed_upload(&directory, purpose, &parts, &main, preview.as_deref())
            })
            .await;
        }
        Ok(media)
    }
}

fn seed_upload(
    directory: &Path,
    purpose: Purpose,
    objects: &[crate::upload::Object],
    main: &Path,
    variant: Option<&Path>,
) -> Result<()> {
    ensure_account(directory, true)?;
    let meta = &objects.first().ok_or(Error::Protocol)?.metadata;
    let (path, meta, edge) = match purpose {
        Purpose::Cosmetic => {
            retain(main, &directory.join(format!("{}.media", meta.sha256)));
            publish(
                &directory.join(format!("{}-160.png", meta.sha256)),
                meta,
                read_bytes(main, meta)?,
                160,
            )?;
            if let (Some(part), Some(path)) = (objects.get(1), variant) {
                let hash = &part.metadata.sha256;
                retain(path, &directory.join(format!("{hash}.media")));
                motion::compile(
                    &directory.join(format!("{hash}-motion.png")),
                    &directory.join(format!("{hash}-motion.json")),
                    &part.metadata,
                    read_bytes(path, &part.metadata)?,
                )?;
            }
            return Ok(());
        }
        Purpose::Avatar => (main, meta, 160),
        Purpose::Image | Purpose::Video => {
            // Only client-generated WebP/MP4 files reach this path. The
            // original camera roll or file picker source is never linked.
            primary_extension(meta, purpose == Purpose::Video)?;
            let dest = directory.join(format!("{}.media", meta.sha256));
            if purpose == Purpose::Video {
                copy_to_cache(main, &dest);
            } else {
                retain(main, &dest);
            }
            (
                variant.ok_or(Error::Protocol)?,
                &objects.get(1).ok_or(Error::Protocol)?.metadata,
                640,
            )
        }
        _ => return Err(Error::Protocol),
    };
    validate_meta(meta, purpose == Purpose::Avatar)?;
    let dest = directory.join(format!("{}-{edge}.png", meta.sha256));
    publish(&dest, meta, read_bytes(path, meta)?, edge)
}

impl PreviewStore {
    pub fn new(root: &Path, session: &Session, base: &str) -> Result<Self> {
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .read_timeout(Duration::from_secs(20))
            .build()?;
        Ok(Self {
            directory: account_directory(root, session),
            server: session.server().clone(),
            account: session.user.id,
            client,
            base: public_url(base)?,
        })
    }

    fn check_account(&self, session: &Session) -> Result<()> {
        if self.account != session.user.id || session.server() != &self.server {
            return Err(Error::Protocol);
        }
        Ok(())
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
        self.check_account(session)?;
        let (source, meta) = self.source(session, preview).await?;
        let edge = if matches!(preview, Preview::Avatar(_)) {
            160
        } else {
            640
        };
        self.picture(session, source, meta, edge, Some(preview))
            .await
    }

    /// Presentation files are selected by a verified snapshot, never a URL
    /// embedded in an admin field. Bounded stills share the account cache.
    pub async fn theme_image(
        &self,
        session: &Session,
        snapshot: &crate::config::Snapshot,
        key: &str,
        icon: bool,
    ) -> Result<PathBuf> {
        self.check_account(session)?;
        let meta = snapshot.resources.get(key).ok_or(Error::Protocol)?;
        if !snapshot.valid()
            || (icon && (meta.width != meta.height || meta.bytes > 4 * MIB || meta.width > 2048))
        {
            return Err(invalid());
        }
        self.visual_image(session, key, meta, if icon { 256 } else { 1280 })
            .await
    }

    async fn visual_image(
        &self,
        session: &Session,
        key: &str,
        meta: &FileMeta,
        edge: u32,
    ) -> Result<PathBuf> {
        if !meta.visual(key)
            || !matches!(
                meta.mime.as_str(),
                "image/webp" | "image/jpeg" | "image/png"
            )
            || meta.duration_ms != 0
            || meta.bytes > 12 * MIB
        {
            return Err(invalid());
        }
        let source = Origin::Public(object_url(&self.base, key, "primary")?);
        self.picture(session, source, meta.clone(), edge, None)
            .await
    }

    async fn picture(
        &self,
        session: &Session,
        source: Origin,
        meta: FileMeta,
        edge: u32,
        preview: Option<Preview>,
    ) -> Result<PathBuf> {
        let file = self.directory.join(format!("{}-{edge}.png", meta.sha256));
        // One cosmetic can be a theme, a badge and a frame. The surface sizes
        // differ, but the signed source bytes are identical. Keep them under the
        // same object lock and derive each requested resolution locally.
        let source_cache = preview
            .is_none()
            .then(|| self.directory.join(format!("{}.media", meta.sha256)));
        let pending = download_gate(source_cache.as_deref().unwrap_or(&file));
        let guard = match pending.clone().try_lock_owned() {
            Ok(guard) => guard,
            Err(_) => {
                let guard = pending.lock_owned().await;
                // Access may have been revoked while another view was fetching.
                if let Some(target) = preview
                    && self.source(session, target).await?.1 != meta
                {
                    return Err(Error::Protocol);
                }
                guard
            }
        };
        let (check, saved, info) = (file.clone(), source_cache.clone(), meta.clone());
        if tokio::task::spawn_blocking(move || {
            cached_picture(&check, saved.as_deref(), &info, edge)
        })
        .await
        .map_err(|_| Error::Cache)??
        {
            return Ok(file);
        }
        let mut raw = Vec::with_capacity(meta.bytes as usize);
        self.fetch(session, source, &meta, &mut raw, None).await?;
        let target = file.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            publish(&target, &meta, &raw, edge)?;
            if let Some(saved) = source_cache {
                let _ = save_visual(&saved, &raw);
            }
            Ok::<_, Error>(())
        })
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
        match source {
            Origin::Private { id, kind } => {
                let object = Private {
                    route: &format!("media/{id}/parts/{kind}"),
                    kind,
                    bytes: meta.bytes,
                    sha256: &meta.sha256,
                };
                object
                    .download(session, &self.client, out, progress)
                    .await?;
            }
            Origin::Public(url) => {
                let response = self.client.get(url).send().await?;
                if response.status() != reqwest::StatusCode::OK
                    || response.content_length().is_some_and(|n| n != meta.bytes)
                    || response
                        .headers()
                        .contains_key(reqwest::header::CONTENT_ENCODING)
                {
                    return Err(Error::Protocol);
                }
                let mut hash = Sha256::new();
                crate::files::stream_response(
                    response,
                    out,
                    &mut hash,
                    0..meta.bytes,
                    meta.bytes,
                    progress,
                )
                .await?;
                if format!("{:x}", hash.finalize()) != meta.sha256 {
                    return Err(invalid());
                }
            }
        }
        out.flush().await?;
        Ok(())
    }

    /// Only a deliberate action fetches the primary. The owner of this future
    /// can drop it at any await point to cancel and erase the partial file.
    pub async fn open(&self, session: &Session, id: i64, progress: &Transfer) -> Result<Opened> {
        self.check_account(session)?;
        progress.run(self.open_view(session, id, progress)).await
    }

    async fn open_view(&self, session: &Session, id: i64, progress: &Transfer) -> Result<Opened> {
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
            ensure_account(parent.parent().ok_or(Error::Cache)?, true)?;
            View::new(&parent)
        })
        .await
        .map_err(|_| Error::Cache)??;
        let path = temp.path().join(format!("primary.{ext}"));
        let cached = self
            .directory
            .join(format!("{}.media", object.metadata.sha256));
        let guard = download_gate(&cached).lock_owned().await;
        let (saved, view, meta) = (cached.clone(), path.clone(), object.metadata.clone());
        let hit = tokio::task::spawn_blocking(move || reuse(&saved, &view, &meta))
            .await
            .map_err(|_| Error::Cache)?;
        if !hit {
            let mut output = tokio::io::BufWriter::with_capacity(
                64 * 1024,
                tokio::fs::File::create_new(&path).await?,
            );
            self.fetch(
                session,
                source,
                &object.metadata,
                &mut output,
                Some(progress),
            )
            .await?;
        }
        // A transfer may outlive a membership or the referencing message.
        let current = session.media(id).await?;
        if current.purpose != media.purpose
            || !current.objects.iter().any(|v| {
                v.kind == "primary" && v.key == object.key && v.metadata == object.metadata
            })
        {
            return Err(Error::Protocol);
        }
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            let result = verify_primary(temp, path.clone(), object.metadata, ext, hit)?;
            if !hit {
                retain(&path, &cached)
            }
            Ok(result)
        })
        .await
        .map_err(|_| Error::Cache)?
    }

    /// Explicit user request only. No directory walks on login or a cache hit.
    pub async fn cache(&self, clear: bool) -> Result<u64> {
        let directory = self.directory.clone();
        tokio::task::spawn_blocking(move || cache_bytes(&directory, clear))
            .await
            .map_err(|_| Error::Cache)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn independent_downloads_and_cancellation_release_their_slots() {
        let root = tempfile::tempdir().unwrap();
        let item = root.path().join("reader/photo.media");
        let gate = download_gate(&item);
        let first = gate.clone().lock_owned().await;
        assert!(download_gate(&item).try_lock().is_err());
        for different in ["reader/video.media", "sender/photo.media"] {
            assert!(
                download_gate(&root.path().join(different))
                    .try_lock()
                    .is_ok()
            );
        }
        let progress = Transfer::default();
        let waiting = progress.run(async { Ok(download_gate(&item).lock_owned().await) });
        tokio::pin!(waiting);
        assert!(futures_util::poll!(&mut waiting).is_pending());
        progress.cancel();
        assert!(matches!(waiting.await, Err(Error::Api(499, _))));
        assert!(gate.try_lock().is_err());
        drop(first);
        assert!(gate.try_lock().is_ok());
        let dead = Arc::downgrade(&gate);
        drop(gate);
        assert!(dead.upgrade().is_none());
    }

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
    fn uploaded_clip_is_independent_of_the_system_export() {
        let root = tempfile::tempdir().unwrap();
        let export = root.path().join("export.mp4");
        let dest = root.path().join("clip.media");
        fs::write(&export, b"original").unwrap();
        copy_to_cache(&export, &dest);
        fs::write(&export, b"modified").unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"original");
    }

    #[test]
    fn disk_cache_has_no_budget_and_clearing_keeps_active_views() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("account");
        fs::create_dir(&directory).unwrap();
        let bytes = b"verified";
        let meta = FileMeta {
            mime: "video/mp4".into(),
            bytes: bytes.len() as u64,
            sha256: format!("{:x}", Sha256::digest(bytes)),
            width: 64,
            height: 64,
            duration_ms: 1000,
        };
        let cached = directory.join(format!("{}.media", meta.sha256));
        let view = directory.join("active.mp4");
        fs::write(&cached, b"changed!").unwrap();
        assert!(!reuse(&cached, &view, &meta));
        assert!(!cached.exists() && !view.exists());
        fs::write(&cached, bytes).unwrap();
        assert!(reuse(&cached, &view, &meta));
        let large = directory.join(format!("{}.media", "1".repeat(64)));
        let size = 150 * MIB;
        fs::File::create(&large).unwrap().set_len(size).unwrap();
        assert_eq!(cache_bytes(&directory, false).unwrap(), size + meta.bytes);
        assert_eq!(cache_bytes(&directory, true).unwrap(), 0);
        assert_eq!(fs::read(view).unwrap(), bytes);
        assert!(!cached.exists() && !large.exists());
    }
    // Logical size only. Sparse files exercise the same 64-bit accounting
    // as a member's history without downloading or allocating actual videos.
    #[cfg(unix)]
    #[test]
    fn local_history_can_exceed_twenty_gibibytes() {
        use std::os::unix::fs::MetadataExt;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("history");
        fs::create_dir(&dir).unwrap();
        let size = 256 * MIB;
        for i in 0..84 {
            let file = fs::File::create(dir.join(format!("{i:064x}.media"))).unwrap();
            if i == 0 {
                file.set_len(MIB).unwrap();
                if file.metadata().unwrap().blocks() != 0 {
                    return; // Avoid allocating real space on non-sparse volumes.
                }
            }
            file.set_len(size).unwrap();
        }
        assert_eq!(cache_bytes(&dir, false).unwrap(), 21 * 1024 * MIB);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 84);
        assert_eq!(cache_bytes(&dir, true).unwrap(), 0);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_never_follows_links() {
        let root = tempfile::tempdir().unwrap();
        let other = root.path().join("unrelated");
        fs::create_dir(&other).unwrap();
        let asset = other.join(format!("{}.media", "a".repeat(64)));
        fs::write(&asset, b"keep").unwrap();
        let link = root.path().join("member");
        std::os::unix::fs::symlink(&other, &link).unwrap();
        assert!(cache_bytes(&link, true).is_err());
        assert!(asset.exists());
    }
    #[test]
    fn verify_before_decoding_and_clear_only_our_files() {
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
        let cached = temp.path().join(format!("{}.media", meta.sha256));
        let thumb = temp.path().join(format!("{}-640.png", meta.sha256));
        fs::write(&cached, [1; 4]).unwrap();
        fs::write(&thumb, [2; 6]).unwrap();
        assert_eq!(cache_bytes(temp.path(), false).unwrap(), 10);
        assert_eq!(cache_bytes(temp.path(), true).unwrap(), 0);
        assert!(old.exists() && file.exists() && !cached.exists() && !thumb.exists());
        meta.sha256 = "../bad".into();
        assert!(validate_meta(&meta, true).is_err());
    }
}
