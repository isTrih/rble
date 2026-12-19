//! Files are private binary objects. The application receives metadata only.
//! Voice intent cancels storage I/O before obtaining a voice ticket. Restart
//! downloads at the last verified range boundary; a PUT always gets a new key.
use crate::{
    Error, Result, Session,
    upload::{self, Encoded, Media, Purpose},
};
pub use rble_protocol::media::{ChannelFile, FilePage, Folder, safe_file_name};
use rble_protocol::media::{DOWNLOAD_CHUNK, Download, FileRequest, Reservation, Upload};
use reqwest::{Client, Method, StatusCode, header};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

pub const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
#[derive(Clone, Copy, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Preparing,
    Paused,
    Transferring,
    Confirming,
}
#[derive(Clone, Copy, Serialize)]
pub struct Progress {
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
}

#[derive(Clone)]
pub struct Transfer {
    stop: CancellationToken,
    report: Arc<dyn Fn(Progress) + Send + Sync>,
    last: Arc<Mutex<Option<Instant>>>,
}

impl Default for Transfer {
    fn default() -> Self {
        Self::new(|_| {})
    }
}
fn cancelled() -> Error {
    Error::Api(499, "cancelled".into())
}
impl Transfer {
    pub fn new(report: impl Fn(Progress) + Send + Sync + 'static) -> Self {
        Self {
            stop: CancellationToken::new(),
            report: Arc::new(report),
            last: Default::default(),
        }
    }
    pub fn cancel(&self) {
        self.stop.cancel()
    }
    pub fn is_cancelled(&self) -> bool {
        self.stop.is_cancelled()
    }
    fn signal(&self, phase: Phase, done: u64, total: u64) {
        (self.report)(Progress { phase, done, total })
    }
    pub(crate) fn progress(&self, done: u64, total: u64) {
        if self.is_cancelled() {
            return;
        }
        let Ok(mut last) = self.last.lock() else {
            return;
        };
        if done < total && last.is_some_and(|time| time.elapsed() < Duration::from_millis(250)) {
            return;
        }
        *last = Some(Instant::now());
        drop(last);
        self.signal(Phase::Transferring, done, total)
    }
    async fn wait(&self, session: &Session, done: u64, total: u64) -> Result<()> {
        if self.is_cancelled() {
            return Err(cancelled());
        }
        if session.voice_active() {
            self.signal(Phase::Paused, done, total);
            tokio::select! {biased;
                _=self.stop.cancelled()=>return Err(cancelled()),
                _=session.wait_for_voice(false)=>{}
            }
        }
        Ok(())
    }
    /// None means the current uncommitted block should be retried after the call.
    async fn run<T>(
        &self,
        session: &Session,
        task: impl Future<Output = Result<T>>,
    ) -> Result<Option<T>> {
        tokio::select! {biased;
            _=self.stop.cancelled()=>Err(cancelled()),
            _=session.wait_for_voice(true)=>Ok(None),
            result=task=>result.map(Some)
        }
    }
}

fn instance(key: &str) -> bool {
    key.len() == 32 && key.bytes().all(|c| c.is_ascii_hexdigit())
}
fn valid_file(f: &ChannelFile) -> bool {
    f.id > 0
        && safe_file_name(&f.name)
        && (1..=MAX_FILE_BYTES).contains(&f.bytes)
        && f.sha256.len() == 64
        && f.sha256
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

impl Session {
    pub async fn files(&self, key: Option<&str>, before: Option<i64>) -> Result<FilePage> {
        let mut route = String::from("files");
        if let Some(key) = key {
            if !instance(key) {
                return Err(Error::Protocol);
            }
            route.push_str(&format!("?instance={key}"));
        }
        if let Some(id) = before {
            if key.is_none() || id <= 0 {
                return Err(Error::Protocol);
            }
            route.push_str(&format!("&before={id}"));
        }
        let page: FilePage = self.call(Method::GET, &route, None).await?;
        if key != page.current.as_ref().map(|d| d.instance.as_str())
            || page.files.len() > 64
            || (key.is_none() && !page.files.is_empty())
            || (key.is_some() && !page.folders.is_empty())
            || page.folders.iter().any(|d| !instance(&d.instance))
            || page
                .files
                .iter()
                .any(|f| !valid_file(f) || before.is_some_and(|i| f.id >= i))
            || page.files.windows(2).any(|w| w[1].id >= w[0].id)
            || page
                .before
                .is_some_and(|n| Some(n) != page.files.last().map(|f| f.id))
        {
            return Err(Error::Protocol);
        }
        Ok(page)
    }
    pub async fn delete_file(&self, id: i64) -> Result<()> {
        let out: Value = self
            .call(Method::DELETE, &format!("files/{id}"), None)
            .await?;
        if id < 1 || out["id"] != id {
            return Err(Error::Protocol);
        }
        Ok(())
    }

    pub async fn upload_file(
        &self,
        key: &str,
        name: &str,
        path: &Path,
        t: &Transfer,
    ) -> Result<Media> {
        if !instance(key) || !safe_file_name(name) {
            return Err(Error::Protocol);
        }
        let _slot = self
            .traffic
            .bulk
            .try_acquire()
            .map_err(|_| Error::Api(409, "transfer_busy".into()))?;
        let http = upload::client()?;
        loop {
            t.wait(self, 0, 0).await?;
            t.signal(Phase::Preparing, 0, 0);
            let binary = Encoded {
                path: path.into(),
                mime: "application/octet-stream".into(),
                width: 0,
                height: 0,
                duration_ms: 0,
            };
            let Some(prepared) = t.run(self, binary.prepare(MAX_FILE_BYTES)).await? else {
                continue;
            };
            let meta = prepared.metadata.clone();
            let input = Upload {
                purpose: Purpose::File,
                channel: Some(key.into()),
                primary: meta.clone(),
                variant: None,
            };
            let body = FileRequest {
                instance: key.into(),
                name: name.into(),
                primary: meta.clone(),
            };
            // Let this small metadata exchange finish so a cancelled reservation
            // can be released even if the user joins a call during the request.
            let plan: Reservation = self
                .call(Method::POST, "files/uploads", Some(json!(body)))
                .await?;
            let ticket = match plan {
                Reservation::Reused { media } => return upload::validate(media, &input),
                Reservation::Upload { ticket } => ticket,
            };
            if ticket.id <= 0 || ticket.uploads.len() != 1 {
                return Err(Error::Protocol);
            }
            let grant = &ticket.uploads[0];
            let url = upload::destination(grant, "primary", &meta, self.storage_loopback())?;
            t.signal(Phase::Transferring, 0, meta.bytes);
            let result = t
                .run(
                    self,
                    upload::send(&self.traffic, &http, url, prepared, Some(t.clone())),
                )
                .await;
            if !matches!(result, Ok(Some(()))) {
                let _ = self
                    .call::<Value>(
                        Method::DELETE,
                        &format!("files/uploads/{}", ticket.id),
                        None,
                    )
                    .await;
                result?;
                continue;
            }
            if self.voice_active() || t.is_cancelled() {
                let _ = self
                    .call::<Value>(
                        Method::DELETE,
                        &format!("files/uploads/{}", ticket.id),
                        None,
                    )
                    .await;
                continue;
            }
            t.signal(Phase::Confirming, meta.bytes, meta.bytes);
            let response = match self.confirm_upload(ticket.id).await {
                Err(Error::Timeout | Error::Transport) => self.confirm_upload(ticket.id).await?,
                other => other?,
            };
            return upload::validate(response, &input);
        }
    }

    /// Caller chooses a local destination. Neither server labels nor MIME values
    /// become paths. A collision or a failed digest never destroys an old file.
    pub async fn download_file(
        &self,
        file: &ChannelFile,
        target: PathBuf,
        t: &Transfer,
    ) -> Result<()> {
        if !valid_file(file) || !target.is_absolute() || target.file_name().is_none() {
            return Err(Error::Protocol);
        }
        let _slot = self
            .traffic
            .bulk
            .try_acquire()
            .map_err(|_| Error::Api(409, "transfer_busy".into()))?;
        t.wait(self, 0, file.bytes).await?;
        let parent = target.parent().ok_or(Error::Cache)?.to_owned();
        let temp = tokio::task::spawn_blocking(move || NamedTempFile::new_in(parent))
            .await
            .map_err(|_| Error::Cache)?
            .map_err(|_| Error::Cache)?;
        let (out, temp) = temp.into_parts();
        let mut out = tokio::fs::File::from_std(out);
        let http = upload::client()?;
        let route = format!("files/{}/download", file.id);
        let object = Private {
            route: &route,
            kind: "primary",
            bytes: file.bytes,
            sha256: &file.sha256,
        };
        let mut offset = 0;
        let mut hash = Sha256::new();
        while offset < file.bytes {
            t.wait(self, offset, file.bytes).await?;
            t.signal(Phase::Transferring, offset, file.bytes);
            let Some(chunk) = t
                .run(self, object.read(self, &http, offset, Some(t)))
                .await?
            else {
                continue;
            };
            out.write_all(&chunk).await.map_err(|_| Error::Cache)?;
            hash.update(&chunk);
            offset += chunk.len() as u64;
        }
        if format!("{:x}", hash.finalize()) != file.sha256 {
            return Err(Error::Protocol);
        }
        t.wait(self, offset, file.bytes).await?;
        out.flush().await.map_err(|_| Error::Cache)?;
        out.sync_all().await.map_err(|_| Error::Cache)?;
        drop(out);
        t.wait(self, offset, file.bytes).await?;
        tokio::task::spawn_blocking(move || {
            temp.persist_noclobber(target).map_err(|_| Error::Cache)
        })
        .await
        .map_err(|_| Error::Cache)??;
        Ok(())
    }
}

pub(crate) struct Private<'a> {
    pub route: &'a str,
    pub kind: &'a str,
    pub bytes: u64,
    pub sha256: &'a str,
}

// The account service returns Retry-After: 60. Retry only the idempotent
// grant request, never an object PUT. Dropping the future (join/cancel)
// also drops the timer and leaves the last verified range intact.
async fn request_part<T, F: Future<Output = Result<T>>>(mut get: impl FnMut() -> F) -> Result<T> {
    match get().await {
        Err(Error::Api(429, _)) => {
            tokio::time::sleep(Duration::from_secs(60)).await;
            get().await
        }
        result => result,
    }
}

impl Private<'_> {
    pub async fn read(
        &self,
        session: &Session,
        http: &Client,
        offset: u64,
        progress: Option<&Transfer>,
    ) -> Result<Vec<u8>> {
        if offset >= self.bytes
            || self.bytes > MAX_FILE_BYTES
            || !offset.is_multiple_of(DOWNLOAD_CHUNK)
        {
            return Err(Error::Protocol);
        }
        let route = format!("{}?offset={offset}", self.route);
        let grant: Download = request_part(|| session.call(Method::GET, &route, None)).await?;
        let end = (offset + DOWNLOAD_CHUNK).min(self.bytes) - 1;
        if grant.bytes != self.bytes
            || grant.sha256 != self.sha256
            || grant.range != format!("bytes={offset}-{end}")
        {
            return Err(Error::Protocol);
        }
        let url = upload::signed_url(
            &grant.url,
            self.kind,
            "private",
            "host;range",
            60,
            session.storage_loopback(),
        )?;
        let mut res = http
            .get(url)
            .header(header::RANGE, grant.range)
            .timeout(Duration::from_secs(90))
            .send()
            .await?;
        let bytes = end + 1 - offset;
        let content = format!("bytes {offset}-{end}/{}", self.bytes);
        if res.status() != StatusCode::PARTIAL_CONTENT
            || res.content_length() != Some(bytes)
            || res.headers().contains_key(header::CONTENT_ENCODING)
            || res
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|h| h.to_str().ok())
                != Some(content.as_str())
        {
            return Err(Error::Protocol);
        }
        let mut buf = Vec::with_capacity(bytes as usize);
        while let Some(chunk) = res.chunk().await? {
            if buf.len() + chunk.len() > bytes as usize {
                return Err(Error::Protocol);
            }
            for part in chunk.chunks(8192) {
                session.traffic.pace(part.len()).await;
                buf.extend_from_slice(part);
            }
            if let Some(t) = progress {
                t.progress(offset + buf.len() as u64, self.bytes)
            }
        }
        if buf.len() != bytes as usize {
            return Err(Error::Protocol);
        }
        Ok(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(start_paused = true)]
    async fn only_rate_limited_grants_wait_one_window_and_retry_once() {
        let limited = || Error::Api(429, "rate_limited".into());
        for second in [Ok(42), Err(limited())] {
            let success = second.is_ok();
            let mut queue = [Err(limited()), second].into_iter();
            let start = tokio::time::Instant::now();
            let result = request_part(|| std::future::ready(queue.next().unwrap())).await;
            assert_eq!(start.elapsed(), Duration::from_secs(60));
            assert_eq!(queue.len(), 0);
            if success {
                assert_eq!(result.unwrap(), 42);
            } else {
                assert!(matches!(result, Err(Error::Api(429, _))));
            }
        }
        for err in [
            Error::Api(403, "forbidden".into()),
            Error::Revoked,
            Error::Transport,
        ] {
            let mut error = Some(err);
            let start = tokio::time::Instant::now();
            let result =
                request_part(|| std::future::ready(Err::<(), _>(error.take().unwrap()))).await;
            assert!(result.is_err());
            assert_eq!(start.elapsed(), Duration::ZERO);
        }
        let mut attempts = 0;
        let grant = request_part(|| {
            attempts += 1;
            std::future::ready(Err::<(), _>(limited()))
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(10), grant)
                .await
                .is_err()
        );
        tokio::time::advance(Duration::from_secs(65)).await;
        assert_eq!(attempts, 1);
    }

    #[test]
    fn labels_are_not_paths_or_content_filters() {
        for good in [
            "🌸 副本.exe",
            "工程.zip.001",
            "程序.sh",
            "文档.rtf",
            "无后缀",
            "1.2.3",
            ".config",
            "会议 12月.avif",
        ] {
            assert!(safe_file_name(good))
        }
        for bad in [
            "CON",
            "NUL .html",
            "lpt¹.cmd",
            "..",
            "a.. ",
            "COM9.txt",
            "a/b",
            "a\\b",
            "a:b",
            "x\u{0}",
            "a\u{202e}.exe",
        ] {
            assert!(!safe_file_name(bad))
        }
    }
    #[test]
    fn private_get_is_confined_to_its_part_and_signed_range() {
        let url = format!(
            "https://example.invalid/r/private/{}/primary?X-Amz-SignedHeaders=host%3Brange&X-Amz-Expires=60&X-Amz-Signature={}",
            "a".repeat(32),
            "b".repeat(64)
        );
        let valid = |raw: &str| {
            upload::signed_url(raw, "primary", "private", "host;range", 60, false).is_ok()
        };
        assert!(valid(&url));
        for bad in [
            url.replace("60&", "61&"),
            url.replace("primary", "poster"),
            url.replace("%3Brange", ""),
            url.replace("private", "media"),
            url.replace("https:", "http:"),
            url.replace("example", "x@example"),
        ] {
            assert!(!valid(&bad))
        }
    }
}
