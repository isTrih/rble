//! Direct uploads. Only the small JSON reservation and confirmation travel
//! over the authenticated transport. Files are streamed on a separate client.
use crate::{Error, Identity, Result, Session};
use futures_util::StreamExt;
pub use rble_protocol::media::{FileMeta, Media, Object, Purpose, Usage};
use rble_protocol::media::{PutGrant, Reservation, Ticket, Upload};
use reqwest::{Body, Client, Method, Url, redirect::Policy};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, time::Duration};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt},
};
use tokio_util::io::ReaderStream;

/// Path of a client-prepared file, never a URL or a server-provided path.
pub struct Encoded {
    pub path: PathBuf,
    pub mime: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u32,
}
pub(crate) struct Prepared {
    pub metadata: FileMeta,
    file: File,
}
impl Encoded {
    pub(crate) async fn prepare(self, max: u64) -> Result<Prepared> {
        if !tokio::fs::metadata(&self.path).await?.is_file() {
            return Err(Error::Protocol);
        }
        let mut file = File::open(self.path).await?;
        let info = file.metadata().await?;
        if !info.is_file() || !(1..=max).contains(&info.len()) {
            return Err(Error::Protocol);
        }
        let mut hasher = Sha256::new();
        let mut bytes = 0;
        let mut chunk = vec![0; 64 * 1024];
        loop {
            let n = file.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            bytes += n as u64;
            if bytes > info.len() {
                return Err(Error::Protocol);
            }
            hasher.update(&chunk[..n]);
        }
        if bytes != info.len() {
            return Err(Error::Protocol);
        }
        file.rewind().await?;
        Ok(Prepared {
            metadata: FileMeta {
                bytes,
                sha256: format!("{:x}", hasher.finalize()),
                mime: self.mime,
                width: self.width,
                height: self.height,
                duration_ms: self.duration_ms,
            },
            file,
        })
    }
}

const SIGNED: &str = "content-length;content-type;host;if-none-match;x-amz-checksum-sha256";
pub(crate) fn signed_url(
    raw: &str,
    kind: &str,
    prefix: &str,
    headers: &str,
    ttl_limit: u32,
    local: bool,
) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| Error::Protocol)?;
    let debug_loopback =
        local && url.scheme() == "http" && matches!(url.host_str(), Some("127.0.0.1" | "[::1]"));
    if (url.scheme() != "https" && !debug_loopback)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.as_str().len() > 8192
        || url.host_str().is_none()
    {
        return Err(Error::Protocol);
    }
    let mut parts = url.path().rsplit('/');
    if parts.next() != Some(kind)
        || !parts.next().is_some_and(|k| {
            k.len() >= 24
                && k.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        })
        || parts.next() != Some(prefix)
    {
        return Err(Error::Protocol);
    }
    let mut signed = false;
    let mut signature = false;
    let mut ttl = false;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "X-Amz-SignedHeaders" if !signed && value == headers => signed = true,
            "X-Amz-Signature"
                if !signature
                    && value.len() == 64
                    && value.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                signature = true
            }
            "X-Amz-Expires"
                if !ttl
                    && value
                        .parse::<u32>()
                        .is_ok_and(|s| (1..=ttl_limit).contains(&s)) =>
            {
                ttl = true
            }
            "X-Amz-SignedHeaders" | "X-Amz-Signature" | "X-Amz-Expires" => {
                return Err(Error::Protocol);
            }
            _ => (),
        }
    }
    if !signed || !signature || !ttl {
        return Err(Error::Protocol);
    }
    Ok(url)
}

pub(crate) fn destination(
    grant: &PutGrant,
    kind: &str,
    file: &FileMeta,
    local: bool,
) -> Result<Url> {
    if grant.kind != kind || file.put_headers().as_ref() != Some(&grant.headers) {
        return Err(Error::Protocol);
    }
    signed_url(&grant.url, kind, "incoming", SIGNED, 180, local)
}

pub(crate) fn validate(media: Media, input: &Upload) -> Result<Media> {
    if media.id < 1
        || media.purpose != input.purpose
        || media.objects.len() != input.parts().count()
    {
        return Err(Error::Protocol);
    }
    let mut root = None;
    for (object, (kind, meta)) in media.objects.iter().zip(input.parts()) {
        let mut path = object.key.split('/');
        let prefix = path.next();
        let key = path.next().ok_or(Error::Protocol)?;
        if object.kind != kind
            || object.metadata != *meta
            || !matches!(prefix, Some("media" | "private"))
            || (input.purpose == Purpose::File && prefix != Some("private"))
            || (prefix == Some("private") && input.channel.is_none())
            || !(24..=128).contains(&key.len())
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            || path.next() != Some(kind)
            || path.next().is_some()
            || root
                .replace((prefix, key))
                .is_some_and(|v| v != (prefix, key))
        {
            return Err(Error::Protocol);
        }
    }
    Ok(media)
}

pub(crate) fn client() -> Result<Client> {
    Ok(Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(900))
        .connect_timeout(Duration::from_secs(8))
        .build()?)
}

pub(crate) async fn send(
    traffic: &crate::traffic::Traffic,
    http: &Client,
    url: Url,
    part: Prepared,
    progress: Option<crate::files::Transfer>,
) -> Result<()> {
    let mut request = http.put(url);
    for (name, value) in part.metadata.put_headers().ok_or(Error::Protocol)? {
        request = request.header(name, value);
    }
    let traffic = traffic.clone();
    let mut sent = 0;
    let total = part.metadata.bytes;
    let reader =
        ReaderStream::with_capacity(part.file.take(part.metadata.bytes), 8192).then(move |chunk| {
            let traffic = traffic.clone();
            let progress = progress.clone();
            sent += chunk.as_ref().map_or(0, |b| b.len() as u64);
            async move {
                if let Ok(bytes) = &chunk {
                    traffic.pace(bytes.len()).await;
                    if let Some(task) = progress {
                        if traffic.active() || task.is_cancelled() {
                            return Err(std::io::ErrorKind::Interrupted.into());
                        }
                        task.progress(sent, total);
                    }
                }
                chunk
            }
        });
    let response = request.body(Body::wrap_stream(reader)).send().await?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(Error::Api(
            response.status().as_u16(),
            "upload_failed".into(),
        ))
    }
}

#[derive(Deserialize)]
pub struct Asset {
    pub id: i64,
    pub revision: i64,
    pub asset: Value,
    #[serde(default)]
    pub static_file: Option<FileMeta>,
}

impl Session {
    pub(crate) fn storage_loopback(&self) -> bool {
        let local = matches!(self.server().host(), "127.0.0.1" | "::1");
        #[cfg(all(target_os = "android", debug_assertions))]
        let local = local || self.server().host() == "10.0.2.2";
        local
    }

    pub async fn media_usage(&self) -> Result<Usage> {
        self.call(Method::GET, "media", None).await
    }
    pub async fn media(&self, id: i64) -> Result<Media> {
        let media: Media = self.call(Method::GET, &format!("media/{id}"), None).await?;
        if id <= 0 || media.id != id || media.objects.len() > 2 {
            return Err(Error::Protocol);
        }
        Ok(media)
    }
    pub async fn asset(&self, id: i64) -> Result<Asset> {
        let asset: Asset = self
            .call(Method::GET, &format!("assets/{id}"), None)
            .await?;
        if asset.id != id || asset.revision < 1 {
            return Err(Error::Protocol);
        }
        Ok(asset)
    }
    pub async fn select_avatar(&self, upload_id: Option<i64>) -> Result<Identity> {
        #[derive(Deserialize)]
        struct Profile {
            user: Identity,
        }
        let (method, input) = match upload_id {
            Some(id) => (Method::PUT, Some(json!({"upload_id":id}))),
            None => (Method::DELETE, None),
        };
        Ok(self.call::<Profile>(method, "me/avatar", input).await?.user)
    }
    /// The caller can repeat confirmation after an ambiguous network failure.
    pub async fn confirm_upload(&self, id: i64) -> Result<Media> {
        let confirmed: Media = self
            .call(Method::POST, &format!("media/uploads/{id}/confirm"), None)
            .await?;
        if confirmed.id != id {
            return Err(Error::Protocol);
        }
        Ok(confirmed)
    }
    pub async fn upload(
        &self,
        purpose: Purpose,
        channel: Option<String>,
        primary: Encoded,
        variant: Option<Encoded>,
    ) -> Result<Media> {
        if purpose == Purpose::File {
            return Err(Error::Protocol);
        }
        let first = primary.prepare(1 << 30).await?;
        let second = match variant {
            Some(p) => Some(p.prepare(1 << 30).await?),
            None => None,
        };
        let input = Upload {
            purpose,
            channel,
            primary: first.metadata.clone(),
            variant: second.as_ref().map(|p| p.metadata.clone()),
        };
        let ticket: Ticket = match self
            .call::<Reservation>(Method::POST, "media/prepare", Some(json!(input)))
            .await
        {
            Ok(Reservation::Reused { media }) => return validate(media, &input),
            Ok(Reservation::Upload { ticket }) => ticket,
            Err(Error::Api(404, _)) => {
                self.call(Method::POST, "media/uploads", Some(json!(input)))
                    .await?
            }
            Err(e) => return Err(e),
        };
        if ticket.id < 1 || ticket.uploads.len() != input.parts().count() {
            return Err(Error::Protocol);
        }
        let local = self.storage_loopback();
        let destinations = input
            .parts()
            .zip(&ticket.uploads)
            .map(|((kind, meta), grant)| destination(grant, kind, meta, local))
            .collect::<Result<Vec<_>>>()?;
        let http = client()?;
        let mut targets = destinations.into_iter();
        let first = send(
            &self.traffic,
            &http,
            targets.next().ok_or(Error::Protocol)?,
            first,
            None,
        );
        if let Some(second) = second {
            tokio::try_join!(
                first,
                send(
                    &self.traffic,
                    &http,
                    targets.next().ok_or(Error::Protocol)?,
                    second,
                    None
                )
            )?;
        } else {
            first.await?;
        }
        let confirmed = match self.confirm_upload(ticket.id).await {
            Err(Error::Timeout | Error::Transport) => self.confirm_upload(ticket.id).await?,
            other => other?,
        };
        validate(confirmed, &input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn grant() -> (PutGrant, FileMeta) {
        let file = FileMeta {
            bytes: 4,
            sha256: "0".repeat(64),
            mime: "image/avif".into(),
            width: 10,
            height: 10,
            duration_ms: 0,
        };
        let url = format!(
            "https://example.invalid/bucket/incoming/{}/primary?X-Amz-SignedHeaders={SIGNED}&X-Amz-Expires=60&X-Amz-Signature={}",
            "a".repeat(32),
            "b".repeat(64)
        );
        (
            PutGrant {
                kind: "primary".into(),
                url,
                headers: file.put_headers().unwrap(),
            },
            file,
        )
    }
    #[test]
    fn rejects_unexpected_headers_destinations_and_file_changes() {
        let (mut grant, file) = grant();
        assert!(destination(&grant, "primary", &file, false).is_ok());
        assert!(destination(&grant, "poster", &file, false).is_err());
        let original = grant.url.clone();
        for raw in [
            original.replace("https:", "http:"),
            original.replace("incoming", "media"),
            original.replace("example.invalid", "account@example.invalid"),
            original.replace("60&", "3600&"),
            original.replace("content-length;", ""),
            original.clone() + "&X-Amz-Expires=1",
            original.clone() + "#redirect",
        ] {
            grant.url = raw;
            assert!(destination(&grant, "primary", &file, false).is_err());
        }
        grant.url = original;
        grant.headers.insert("authorization".into(), "extra".into());
        assert!(destination(&grant, "primary", &file, false).is_err());
        grant.headers.remove("authorization");
        grant.headers.insert("content-length".into(), "20".into());
        assert!(destination(&grant, "primary", &file, false).is_err());
    }
}
