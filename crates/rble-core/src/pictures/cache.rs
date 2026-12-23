//! Per-account disk cache. Ask the service for authorized metadata before a
//! read, including on a cache hit. No user-supplied URL is fetched implicitly.
mod blobs;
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

// Native decoders require real paths. Only keep their derived files while
// this session is alive. Several media/theme workers can share the same lease.
#[derive(Default)]
pub(crate) struct Renders(Mutex<Option<View>>);
impl Renders {
    fn path(&self, directory: &Path) -> Result<PathBuf> {
        let mut active = self.0.lock().map_err(|_| Error::Cache)?;
        if let Some(view) = &*active
            && view.path().parent().and_then(Path::parent) == Some(directory)
            && fs::symlink_metadata(view.path()).is_ok_and(|m| m.is_dir())
        {
            return Ok(view.path().to_owned());
        }
        ensure_account(directory, true)?;
        let parent = directory.join("views");
        view::reclaim(&parent);
        let view = View::new(&parent)?;
        let path = view.path().to_owned();
        *active = Some(view);
        Ok(path)
    }

    /// Native editors need a real PNG, while the persistent cache only stores
    /// the encoded objects in SQLite. Use the confirmed local encodes directly
    /// so this also works on a deduplication hit or a failed cache insert.
    pub(super) fn cosmetic(
        &self,
        directory: &Path,
        objects: &[crate::upload::Object],
        main: &Path,
        variant: Option<&Path>,
    ) -> Result<(PathBuf, Option<Motion>)> {
        let dir = self.path(directory)?;
        let meta = &objects.first().ok_or(Error::Protocol)?.metadata;
        let still = dir.join(format!("{}-160.png", meta.sha256));
        if !cached_picture(&still, None, meta, 160)? {
            publish(&still, meta, read_bytes(main, meta)?, 160)?;
        }
        let animation = objects.get(1).zip(variant).and_then(|(object, path)| {
            let meta = &object.metadata;
            let png = dir.join(format!("{}-motion.png", meta.sha256));
            let times = dir.join(format!("{}-motion.json", meta.sha256));
            Motion::read(&png, &times)
                .or_else(|| motion::compile(&png, &times, meta, read_bytes(path, meta).ok()?).ok())
        });
        Ok((still, animation))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Deserialize, Serialize)]
#[serde(
    rename_all = "snake_case",
    tag = "kind",
    content = "id",
    deny_unknown_fields
)]
pub enum Preview {
    Avatar(i64),
    ChannelIcon(i64),
    Image(i64),
    Video(i64),
}

#[derive(Clone)]
pub struct PreviewStore {
    directory: PathBuf,
    renders: Arc<Renders>,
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

fn legacy_name(name: &str) -> bool {
    let Some((hash, suffix)) = name.split_at_checked(64) else {
        return false;
    };
    matches!(
        suffix,
        "-160.png"
            | "-640.png"
            | "-256.png"
            | "-1280.png"
            | "-motion.png"
            | "-motion.json"
            | ".media"
    ) && hash
        .bytes()
        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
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
    let mut bytes = blobs::bytes(directory, clear)?;
    for e in entries {
        let e = e?;
        let name = e.file_name();
        if !name.to_str().is_some_and(legacy_name) || !e.file_type()?.is_file() {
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

// Open viewers own an independent file. Migrate pre-19 media only after
// verifying its hash; a full disk must leave the old cache usable.
fn restore_primary(path: &Path, target: &Path, meta: &FileMeta) -> bool {
    let Some(directory) = path.parent() else {
        return false;
    };
    if let Ok(mut out) = fs::File::create_new(target) {
        if blobs::get(directory, meta, &mut out).is_ok() {
            return true;
        }
        drop(out);
        let _ = fs::remove_file(target);
    }
    if !reuse(path, target, meta) {
        return false;
    }
    if blobs::put_file(directory, meta, target).is_ok() {
        let _ = fs::remove_file(path);
    }
    true
}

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

// If a previously published file exists, import it lazily without a second download.
fn verified_visual(target: &Path, meta: &FileMeta) -> Option<Vec<u8>> {
    let directory = target.parent()?;
    let mut bytes = Vec::new();
    if blobs::get(directory, meta, &mut bytes).is_ok() {
        return Some(bytes);
    }
    let raw = read_bytes(target, meta)
        .ok()
        .filter(|raw| valid(raw, meta))?;
    if blobs::put(directory, meta, raw.as_slice()).is_ok() {
        let _ = fs::remove_file(target);
    }
    Some(raw)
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
        && let Some(raw) = verified_visual(saved, meta)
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
    // Preserve fine edges of small portraits and icons. This runs once
    // when populating the disk cache, never in a render or audio callback.
    let image = if edge <= 256 && w.max(h) > edge {
        image.resize(edge, edge, image::imageops::FilterType::Lanczos3)
    } else {
        fit(image, edge)
    };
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
        let directory = account_directory(root, self);
        if clear {
            let old = self.renders.0.lock().map_err(|_| Error::Cache)?.take();
            drop(old);
        }
        cache_bytes(&directory, clear)
    }

    /// Move only this member's cache between the native application's private
    /// directories. Do not traverse links or overwrite an existing cache.
    pub fn move_media_cache(&self, from: &Path, to: &Path) {
        let source = account_directory(from, self);
        let dest = account_directory(to, self);
        if source == dest
            || ensure_account(&source, false).is_err()
            || !fs::symlink_metadata(&source).is_ok_and(|m| m.is_dir())
            || fs::symlink_metadata(&dest).is_ok()
        {
            return;
        }
        if let Some(parent) = dest.parent()
            && ensure_directory(parent, true).is_ok()
        {
            let _ = fs::rename(source, dest);
        }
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
    if !matches!(
        purpose,
        Purpose::Cosmetic
            | Purpose::Avatar
            | Purpose::ProfileCover
            | Purpose::ChannelIcon
            | Purpose::Image
            | Purpose::Video
    ) {
        return Err(Error::Protocol);
    }
    let meta = &objects.first().ok_or(Error::Protocol)?.metadata;
    if matches!(purpose, Purpose::Image | Purpose::Video) {
        primary_extension(meta, purpose == Purpose::Video)?;
    }
    blobs::put_file(directory, meta, main)?;
    if let (Some(part), Some(path)) = (objects.get(1), variant) {
        blobs::put_file(directory, &part.metadata, path)?;
    }
    Ok(())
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
            renders: session.renders.clone(),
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
            Preview::Image(id) | Preview::Video(id) | Preview::ChannelIcon(id) => {
                let media = session.media(id).await?;
                let (purpose, kind) = if matches!(preview, Preview::ChannelIcon(_)) {
                    (Purpose::ChannelIcon, "primary")
                } else if matches!(preview, Preview::Image(_)) {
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
                if purpose == Purpose::ChannelIcon
                    && (!part.key.starts_with("private/")
                        || part.metadata.width != part.metadata.height)
                {
                    return Err(Error::Protocol);
                }
                (part.key, kind, part.metadata)
            }
        };
        validate_meta(
            &metadata,
            matches!(preview, Preview::Avatar(_) | Preview::ChannelIcon(_)),
        )?;
        let id = match preview {
            Preview::Avatar(_) => None,
            Preview::Image(id) | Preview::Video(id) | Preview::ChannelIcon(id) => Some(id),
        };
        Ok((origin(&self.base, &key, kind, id)?, metadata))
    }

    pub async fn preview(&self, session: &Session, preview: Preview) -> Result<PathBuf> {
        self.check_account(session)?;
        let (source, meta) = self.source(session, preview).await?;
        let edge = if matches!(preview, Preview::Avatar(_) | Preview::ChannelIcon(_)) {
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
        let file = self
            .renders
            .path(&self.directory)?
            .join(format!("{}-{edge}.png", meta.sha256));
        // Different projections and preview requests share one verified source.
        let source_cache = self.directory.join(format!("{}.media", meta.sha256));
        let pending = download_gate(&source_cache);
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
        let legacy = self.directory.join(format!("{}-{edge}.png", meta.sha256));
        let (check, saved, info) = (file.clone(), source_cache.clone(), meta.clone());
        if tokio::task::spawn_blocking(move || {
            if !check.exists() && cached_picture(&legacy, None, &info, edge)? {
                // Older clients kept only rendered thumbnails. Use them until
                // the member clears the cache rather than downloading again.
                let _ = fs::hard_link(legacy, &check);
            }
            cached_picture(&check, Some(&saved), &info, edge)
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
            if let Some(directory) = source_cache.parent() {
                let _ = blobs::put(directory, &meta, raw.as_slice());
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
        let hit = tokio::task::spawn_blocking(move || restore_primary(&saved, &view, &meta))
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
            let result = verify_primary(temp, path.clone(), object.metadata.clone(), ext, hit)?;
            if !hit && let Some(directory) = cached.parent() {
                let _ = blobs::put_file(directory, &object.metadata, &path);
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
        let meta = FileMeta {
            mime: "video/mp4".into(),
            bytes: 8,
            sha256: format!("{:x}", Sha256::digest(b"original")),
            width: 64,
            height: 64,
            duration_ms: 1000,
        };
        fs::write(&export, b"original").unwrap();
        blobs::put_file(root.path(), &meta, &export).unwrap();
        fs::write(&export, b"modified").unwrap();
        assert!(blobs::put_file(root.path(), &meta, &export).is_err());
        let mut read = Vec::new();
        blobs::get(root.path(), &meta, &mut read).unwrap();
        assert_eq!(read, b"original");
        assert_eq!(cache_bytes(root.path(), false).unwrap(), meta.bytes);
        assert_eq!(cache_bytes(root.path(), true).unwrap(), 0);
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
