//! Signed, non-executable artwork shared by the four native clients. The
//! account API and the voice transport never receive or forward these bytes.
use super::*;
use crate::release_channel;
use rble_protocol::{
    release::{MAX_INDEX, ORIGIN},
    resources::{self, Manifest},
};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone)]
pub struct ResourcePack {
    pub manifest: Manifest,
    pub splash: Option<PathBuf>,
    pub background: Option<PathBuf>,
    pub motion: Option<Motion>,
}

pub struct ResourceFeed {
    renders: Arc<Renders>,
    directory: PathBuf,
    index: PathBuf,
    client: Client,
    #[cfg(test)]
    fixture: Option<(String, Vec<u8>)>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl ResourceFeed {
    /// Self-hosted servers must never cause a request to the official feed.
    pub fn new(root: &Path, session: &Session) -> Option<Self> {
        if session.server() != &crate::ServerAddress::default() {
            return None;
        }
        let mut feed = Self::in_directory(root, account_directory(root, session))?;
        feed.renders = session.renders.clone();
        Some(feed)
    }

    fn in_directory(root: &Path, directory: PathBuf) -> Option<Self> {
        let client = Client::builder()
            .https_only(true)
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(6))
            .timeout(Duration::from_secs(35))
            .build()
            .ok()?;
        Some(Self {
            renders: Default::default(),
            directory,
            index: root.join(format!("resources-{}-v1.json", release_channel().name())),
            client,
            #[cfg(test)]
            fixture: None,
        })
    }

    fn authenticated(&self, bytes: &[u8]) -> Result<Manifest> {
        #[cfg(test)]
        if let Some((_, key)) = &self.fixture {
            return resources::verify(bytes, release_channel(), key).map_err(|_| invalid());
        }
        resources::authenticated(bytes, release_channel()).map_err(|_| invalid())
    }

    async fn installed(&self) -> Result<Option<Manifest>> {
        use tokio::fs;
        let info = match fs::symlink_metadata(&self.index).await {
            Ok(info) => info,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(Error::Cache),
        };
        if !info.is_file() || info.len() > MAX_INDEX as u64 {
            return Err(Error::Cache);
        }
        let raw = fs::read(&self.index).await?;
        self.authenticated(&raw).map(Some)
    }

    /// Offline restoration performs no HTTP requests and rejects expired data.
    pub async fn restore(&self) -> Result<Option<ResourcePack>> {
        let Some(manifest) = self.installed().await?.filter(|m| m.active(now())) else {
            return Ok(None);
        };
        self.prepare(manifest, false).await.map(Some)
    }

    /// An equal issued revision is reusable. Missing local objects (for example
    /// after clearing the media cache) will be repopulated only if needed.
    pub async fn refresh(&self, active: Option<&ResourcePack>) -> Result<Option<ResourcePack>> {
        let raw = self
            .fetch(&Manifest::url(release_channel()), MAX_INDEX)
            .await?;
        let manifest = self.authenticated(&raw)?;
        let installed = self.installed().await?;
        if !manifest.active(now())
            || installed.as_ref().is_some_and(|m| !manifest.follows(m))
            || active.is_some_and(|v| !manifest.follows(&v.manifest))
        {
            return Err(invalid());
        }
        if active.is_some_and(|v| v.manifest == manifest && v.available())
            && installed.as_ref() == Some(&manifest)
        {
            return Ok(None);
        }
        let ready = self.prepare(manifest, true).await?;
        // The small signed pointer is the only mutable file. Recheck the
        // rollback floor after downloads; a failed commit never reaches UI.
        let guard = download_gate(&self.index).lock_owned().await;
        // A second desktop process can share this index. Only lock during
        // activation, never across a network request or image decoding.
        let lock = self.index.with_extension("lock");
        let lease = tokio::task::spawn_blocking(move || {
            if fs::symlink_metadata(&lock).is_ok_and(|m| !m.is_file()) {
                return Err(Error::Cache);
            }
            let file = fs::File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(lock)?;
            file.try_lock().map_err(|_| Error::Cache)?;
            Ok::<_, Error>((file, guard))
        })
        .await
        .map_err(|_| Error::Cache)??;
        let floor = self.installed().await?;
        if !ready.manifest.active(now())
            || floor.as_ref().is_some_and(|m| !ready.manifest.follows(m))
        {
            return Err(invalid());
        }
        if floor.as_ref() != Some(&ready.manifest) {
            let index = self.index.clone();
            tokio::task::spawn_blocking(move || {
                // The write can finish after the caller cancels its future.
                let _lease = lease;
                atomic(&index, &raw)
            })
            .await
            .map_err(|_| Error::Cache)??;
        }
        Ok(Some(ready))
    }

    async fn prepare(&self, manifest: Manifest, online: bool) -> Result<ResourcePack> {
        let splash = self.still(manifest.splash.as_ref(), online).await?;
        let background = if manifest.background == manifest.splash {
            splash.clone()
        } else {
            self.still(manifest.background.as_ref(), online).await?
        };
        let motion = if let Some(meta) = &manifest.animation {
            let rendered = self.renders.path(&self.directory)?;
            let path = rendered.join(format!("{}-motion.png", meta.sha256));
            let timing = rendered.join(format!("{}-motion.json", meta.sha256));
            let data = self.content(meta, online).await?;
            let info = meta.clone();
            Some(
                tokio::task::spawn_blocking(move || {
                    if let Some(sheet) = Motion::read(&path, &timing) {
                        return Ok(sheet);
                    }
                    motion::compile(&path, &timing, &info, data)
                })
                .await
                .map_err(|_| Error::Cache)??,
            )
        } else {
            None
        };
        Ok(ResourcePack {
            manifest,
            splash,
            background,
            motion,
        })
    }

    async fn still(&self, meta: Option<&FileMeta>, online: bool) -> Result<Option<PathBuf>> {
        let Some(meta) = meta else { return Ok(None) };
        let path = self
            .renders
            .path(&self.directory)?
            .join(format!("{}-1280.png", meta.sha256));
        let data = self.content(meta, online).await?;
        let info = meta.clone();
        tokio::task::spawn_blocking(move || {
            if !cached_picture(&path, None, &info, 1280)? {
                publish(&path, &info, data, 1280)?;
            }
            Ok(Some(path))
        })
        .await
        .map_err(|_| Error::Cache)?
    }

    async fn content(&self, meta: &FileMeta, online: bool) -> Result<Vec<u8>> {
        let path = self.directory.join(format!("{}.media", meta.sha256));
        let _guard = download_gate(&path).lock_owned().await;
        let (target, info) = (path.clone(), meta.clone());
        let hit = tokio::task::spawn_blocking(move || {
            ensure_account(target.parent().ok_or(Error::Cache)?, true)?;
            Ok::<_, Error>(verified_visual(&target, &info))
        })
        .await
        .map_err(|_| Error::Cache)??;
        if let Some(bytes) = hit {
            return Ok(bytes);
        }
        if !online {
            return Err(Error::Cache);
        }
        let url = format!("{ORIGIN}/resources/{}", object_name(meta)?);
        let data = self.fetch(&url, meta.bytes as usize).await?;
        let info = meta.clone();
        tokio::task::spawn_blocking(move || {
            if !valid(&data, &info) {
                return Err(invalid());
            }
            blobs::put(path.parent().ok_or(Error::Cache)?, &info, data.as_slice())?;
            Ok(data)
        })
        .await
        .map_err(|_| Error::Cache)?
    }

    async fn fetch(&self, url: &str, max: usize) -> Result<Vec<u8>> {
        #[cfg(test)]
        let url = match &self.fixture {
            Some((origin, _)) => url.replacen(ORIGIN, origin, 1),
            None => url.to_owned(),
        };
        let mut response = self.client.get(url).send().await?;
        if response.status() != 200
            || response.content_length().is_some_and(|n| n > max as u64)
            || response
                .headers()
                .contains_key(reqwest::header::CONTENT_ENCODING)
        {
            return Err(invalid());
        }
        let mut bytes = Vec::with_capacity(response.content_length().unwrap_or_default() as usize);
        while let Some(chunk) = response.chunk().await? {
            if chunk.len() > max - bytes.len() {
                return Err(invalid());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
}

impl ResourcePack {
    fn available(&self) -> bool {
        self.splash
            .iter()
            .chain(&self.background)
            .chain(self.motion.iter().map(|m| &m.path))
            .all(|path| fs::symlink_metadata(path).is_ok_and(|info| info.is_file()))
    }
}
fn object_name(meta: &FileMeta) -> Result<String> {
    let ext = match meta.mime.as_str() {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        _ => return Err(invalid()),
    };
    Ok(format!("{}.{ext}", meta.sha256))
}

fn atomic(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut file = NamedTempFile::new_in(path.parent().ok_or(Error::Cache)?)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|_| Error::Cache)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::AsyncReadExt;

    fn envelope(manifest: &Manifest, key: &Ed25519KeyPair) -> Vec<u8> {
        let payload = serde_json::to_vec(manifest).unwrap();
        serde_json::to_vec(
            &json!({"payload":B64.encode(&payload),"signature":B64.encode(key.sign(&payload))}),
        )
        .unwrap()
    }

    fn image(color: u8) -> (FileMeta, Vec<u8>) {
        let mut file = Cursor::new(Vec::new());
        image::RgbImage::from_pixel(48, 24, image::Rgb([color, 32, 64]))
            .write_to(&mut file, ImageFormat::Png)
            .unwrap();
        let bytes = file.into_inner();
        (
            FileMeta {
                bytes: bytes.len() as u64,
                sha256: format!("{:x}", Sha256::digest(&bytes)),
                mime: "image/png".into(),
                width: 48,
                height: 24,
                duration_ms: 0,
            },
            bytes,
        )
    }

    #[tokio::test]
    #[ignore = "requires a signed data pack from the release staging directory"]
    async fn staged_resources_decode_with_official_key() {
        let dir = PathBuf::from(std::env::var_os("RBLE_RESOURCE_DIR").unwrap());
        let tmp = tempfile::tempdir().unwrap();
        let feed =
            ResourceFeed::in_directory(tmp.path(), tmp.path().join("previews/member")).unwrap();
        let data = fs::read(dir.join(feed.index.file_name().unwrap())).unwrap();
        let manifest = feed.authenticated(&data).unwrap();
        assert!(manifest.active(now()));
        ensure_account(&feed.directory, true).unwrap();
        for meta in [&manifest.splash, &manifest.background, &manifest.animation]
            .into_iter()
            .flatten()
        {
            let source = dir.join(object_name(meta).unwrap());
            let dest = feed.directory.join(format!("{}.media", meta.sha256));
            assert_eq!(fs::copy(source, dest).unwrap(), meta.bytes);
        }
        let pack = feed.prepare(manifest, false).await.unwrap();
        assert!(pack.available());
        atomic(&feed.index, &data).unwrap();
        assert_eq!(
            feed.restore().await.unwrap().unwrap().manifest,
            pack.manifest
        );
    }

    #[tokio::test]
    #[ignore = "requires a published signed resource manifest and network access"]
    async fn published_resources_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let feed =
            ResourceFeed::in_directory(tmp.path(), tmp.path().join("previews/member")).unwrap();
        let pack = feed.refresh(None).await.unwrap().unwrap();
        assert!(pack.available());
        if let Some(dir) = std::env::var_os("RBLE_RESOURCE_DIR") {
            let staged = Path::new(&dir).join(feed.index.file_name().unwrap());
            assert_eq!(fs::read(staged).unwrap(), fs::read(&feed.index).unwrap());
        }
        assert!(feed.refresh(Some(&pack)).await.unwrap().is_none());
        let offline = feed.restore().await.unwrap().unwrap();
        assert_eq!(offline.manifest, pack.manifest);
        assert!(offline.available());
    }

    #[tokio::test]
    async fn signed_pack_uses_deltas_and_a_single_atomic_activation() {
        let temp = tempfile::tempdir().unwrap();
        let key = Ed25519KeyPair::from_seed_unchecked(&[27; 32]).unwrap();
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        let feed = ResourceFeed {
            renders: Default::default(),
            directory: temp.path().join("previews").join("member"),
            index: temp.path().join("index"),
            client: Client::builder()
                .no_proxy()
                .redirect(Policy::none())
                .build()
                .unwrap(),
            fixture: Some((url, key.public_key().as_ref().to_vec())),
        };
        let routes = Arc::new(Mutex::new(HashMap::<String, Vec<u8>>::new()));
        let reads = Arc::new(AtomicUsize::new(0));
        let content = routes.clone();
        let count = reads.clone();
        let handle = tokio::spawn(async move {
            loop {
                let (mut socket, _) = server.accept().await.unwrap();
                let mut bytes = Vec::new();
                while !bytes.ends_with(b"\r\n\r\n") {
                    assert!(bytes.len() < 8192);
                    if socket.read_buf(&mut bytes).await.unwrap() == 0 {
                        break;
                    }
                }
                let req = String::from_utf8(bytes).unwrap();
                assert!(!req.to_lowercase().contains("authorization"));
                let path = req.split_whitespace().nth(1).unwrap();
                if path.starts_with("/resources/") {
                    count.fetch_add(1, Ordering::Relaxed);
                }
                let body = content.lock().unwrap()[path].clone();
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                socket.write_all(header.as_bytes()).await.unwrap();
                socket.write_all(&body).await.unwrap();
            }
        });
        let index = Manifest::url(release_channel())
            .strip_prefix(ORIGIN)
            .unwrap()
            .to_owned();
        let offer = |m: &Manifest| {
            routes
                .lock()
                .unwrap()
                .insert(index.clone(), envelope(m, &key));
        };
        let serve = |meta: &FileMeta, bytes: Vec<u8>| {
            routes
                .lock()
                .unwrap()
                .insert(format!("/resources/{}.png", meta.sha256), bytes);
        };
        let (one, first) = image(33);
        let (two, second) = image(87);
        let mut m = Manifest {
            schema: "rble.resources.v1".into(),
            channel: release_channel(),
            revision: 1,
            issued: now() - 120,
            expires: now() + 1800,
            colors: None,
            font: None,
            welcome: None,
            splash: Some(one.clone()),
            background: Some(one.clone()),
            animation: None,
        };
        offer(&m);
        serve(&one, first.clone());
        let previous = feed.refresh(None).await.unwrap().unwrap();
        assert!(previous.available());
        assert_eq!(reads.load(Ordering::Relaxed), 1);
        assert!(feed.refresh(Some(&previous)).await.unwrap().is_none());
        assert!(feed.restore().await.unwrap().unwrap().available());
        assert_eq!(reads.load(Ordering::Relaxed), 1);

        m.revision = 2;
        m.splash = Some(two.clone());
        offer(&m);
        serve(&two, vec![0; second.len()]);
        assert!(feed.refresh(Some(&previous)).await.is_err());
        assert_eq!(
            feed.restore().await.unwrap().unwrap().manifest,
            previous.manifest
        );
        assert_eq!(reads.load(Ordering::Relaxed), 2);

        serve(&two, second);
        {
            // A separate process is switching packs. Reuse the downloaded
            // object on the next attempt, but never publish it without a lock.
            let lease = fs::File::options()
                .read(true)
                .write(true)
                .open(feed.index.with_extension("lock"))
                .unwrap();
            lease.try_lock().unwrap();
            assert!(feed.refresh(Some(&previous)).await.is_err());
            assert_eq!(feed.installed().await.unwrap().unwrap().revision, 1);
        }
        let active = feed.refresh(Some(&previous)).await.unwrap().unwrap();
        assert_eq!(active.manifest.revision, 2);
        assert_eq!(reads.load(Ordering::Relaxed), 3);
        assert_eq!(active.background, previous.background);
        assert_ne!(active.splash, previous.splash);
        offer(&previous.manifest);
        assert!(feed.refresh(None).await.is_err());
        m.welcome = Some("replacement".into());
        offer(&m);
        assert!(feed.refresh(None).await.is_err());
        m.revision = 3;
        m.expires = now() - 1;
        offer(&m);
        assert!(feed.refresh(None).await.is_err());
        assert_eq!(reads.load(Ordering::Relaxed), 3);
        assert_eq!(
            feed.restore().await.unwrap().unwrap().manifest,
            active.manifest
        );

        // Same size corruption must be detected locally. Repair only that object.
        rusqlite::Connection::open(feed.directory.join("media.sqlite"))
            .unwrap()
            .execute(
                "UPDATE objects SET data=zeroblob(length(data)) WHERE digest=?1",
                [&one.sha256],
            )
            .unwrap();
        assert!(feed.restore().await.is_err());
        offer(&active.manifest);
        assert!(feed.refresh(None).await.unwrap().unwrap().available());
        assert_eq!(reads.load(Ordering::Relaxed), 4);
        assert_eq!(cache_bytes(&feed.directory, true).unwrap(), 0);
        assert!(feed.restore().await.is_err());
        assert_eq!(feed.installed().await.unwrap().unwrap().revision, 2);
        assert!(
            feed.refresh(Some(&active))
                .await
                .unwrap()
                .unwrap()
                .available()
        );
        assert_eq!(reads.load(Ordering::Relaxed), 6);
        handle.abort();
        assert!(feed.restore().await.unwrap().unwrap().available());
    }
}
