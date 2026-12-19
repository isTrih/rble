//! Files are private binary objects. The application receives metadata only.
//! Cancellation is explicit or tied to the session lifetime. Joining voice,
//! switching channels and reconnecting never suspend a file transfer.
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
use tokio::io::{AsyncWrite, AsyncWriteExt, BufWriter};
use tokio_util::sync::CancellationToken;

pub const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
#[derive(Clone, Copy, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Preparing,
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
    fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(cancelled())
        } else {
            Ok(())
        }
    }

    pub(crate) async fn run<T>(&self, task: impl Future<Output = Result<T>>) -> Result<T> {
        tokio::select! {biased;
            _=self.stop.cancelled()=>Err(cancelled()),
            result=task=>result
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
        t.check()?;
        t.signal(Phase::Preparing, 0, 0);
        let http = upload::client()?;
        let binary = Encoded {
            path: path.into(),
            mime: "application/octet-stream".into(),
            width: 0,
            height: 0,
            duration_ms: 0,
        };
        let prepared = t.run(binary.prepare(MAX_FILE_BYTES)).await?;
        t.check()?;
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
        // Finish this small exchange so cancellation can release the slot.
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
            .run(upload::send(&http, url, prepared, Some(t.clone())))
            .await
            .and_then(|_| t.check());
        if let Err(error) = result {
            let _ = self
                .call::<Value>(
                    Method::DELETE,
                    &format!("files/uploads/{}", ticket.id),
                    None,
                )
                .await;
            return Err(error);
        }
        t.signal(Phase::Confirming, meta.bytes, meta.bytes);
        let response = match self.confirm_upload(ticket.id).await {
            Err(Error::Timeout | Error::Transport) => self.confirm_upload(ticket.id).await?,
            other => other?,
        };
        upload::validate(response, &input)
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
        t.check()?;
        let parent = target.parent().ok_or(Error::Cache)?.to_owned();
        let temp = tokio::task::spawn_blocking(move || NamedTempFile::new_in(parent))
            .await
            .map_err(|_| Error::Cache)?
            .map_err(|_| Error::Cache)?;
        let (out, temp) = temp.into_parts();
        let mut out = BufWriter::with_capacity(64 * 1024, tokio::fs::File::from_std(out));
        let http = upload::client()?;
        let route = format!("files/{}/download", file.id);
        let object = Private {
            route: &route,
            kind: "primary",
            bytes: file.bytes,
            sha256: &file.sha256,
        };
        t.signal(Phase::Transferring, 0, file.bytes);
        t.run(object.download(self, &http, &mut out, Some(t)))
            .await?;
        t.check()?;
        out.flush().await.map_err(|_| Error::Cache)?;
        out.get_ref().sync_all().await.map_err(|_| Error::Cache)?;
        drop(out);
        t.check()?;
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
// grant request, never an object PUT. Dropping the future (cancel/logout)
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
    pub async fn download(
        &self,
        session: &Session,
        http: &Client,
        out: &mut (impl AsyncWrite + Unpin),
        progress: Option<&Transfer>,
    ) -> Result<()> {
        let mut hash = Sha256::new();
        for offset in (0..self.bytes).step_by(DOWNLOAD_CHUNK as usize) {
            let response = self.range(session, http, offset).await?;
            let end = (offset + DOWNLOAD_CHUNK).min(self.bytes);
            stream_response(response, out, &mut hash, offset..end, self.bytes, progress).await?;
        }
        if format!("{:x}", hash.finalize()) != self.sha256 {
            return Err(Error::Protocol);
        }
        Ok(())
    }

    async fn range(
        &self,
        session: &Session,
        http: &Client,
        offset: u64,
    ) -> Result<reqwest::Response> {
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
        let res = http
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
        Ok(res)
    }
}

// Authenticate the range headers before the first byte. Stream into the
// unpublished file and hash incrementally, without allocating the full range
// or monopolising the caller's executor during a large local download.
pub(crate) async fn stream_response(
    mut response: reqwest::Response,
    out: &mut (impl AsyncWrite + Unpin),
    hash: &mut Sha256,
    range: std::ops::Range<u64>,
    total: u64,
    progress: Option<&Transfer>,
) -> Result<()> {
    let mut offset = range.start;
    let mut budget = 0;
    while let Some(chunk) = response.chunk().await? {
        if offset + chunk.len() as u64 > range.end {
            return Err(Error::Protocol);
        }
        for part in chunk.chunks(64 * 1024) {
            out.write_all(part).await.map_err(|_| Error::Cache)?;
            hash.update(part);
            offset += part.len() as u64;
            budget += part.len();
            if budget >= 64 * 1024 {
                tokio::task::yield_now().await;
                budget = 0;
            }
        }
        if let Some(t) = progress {
            t.progress(offset, total);
        }
    }
    if offset != range.end {
        return Err(Error::Protocol);
    }
    Ok(())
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
