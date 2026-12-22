//! Sign PUTs and issue object-store control requests. There is deliberately
//! no GET or body upload method here. The bucket alone handles media bytes.
use crate::{Error, Result};
use axum::http::StatusCode;
use quick_xml::{Reader, events::Event};
use rble_protocol::media::{FileMeta, PutGrant};
use reqwest::{Client, redirect::Policy};
use rusty_s3::{Bucket, Credentials, S3Action, UrlStyle};
use std::{env, fs, os::unix::fs::PermissionsExt, time::Duration};
use tokio::sync::Semaphore;
use url::Url;

pub(super) const PUT_TTL: Duration = Duration::from_secs(180);
const CONTROL_TTL: Duration = Duration::from_secs(30);
const CONFIG: Error = Error::bad("invalid_media_config");
const UNAVAILABLE: Error = Error::new(StatusCode::BAD_GATEWAY, "object_store_unavailable");
const MISMATCH: Error = Error::conflict("object_mismatch");

// CopyObject may send a 200 status and whitespace while the provider is
// still working, followed by an XML error. Read the *control* response to
// completion. No object data is requested, even on failure.
async fn copy_response(mut response: reqwest::Response) -> Result<()> {
    match response.status() {
        StatusCode::PRECONDITION_FAILED => return Err(MISMATCH),
        StatusCode::OK => (),
        _ => return Err(UNAVAILABLE),
    }
    let mut xml = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| UNAVAILABLE)? {
        if xml.len() + chunk.len() > 32 * 1024 {
            return Err(UNAVAILABLE);
        }
        xml.extend_from_slice(&chunk);
    }
    verify_copy(&xml)
}

fn verify_copy(xml: &[u8]) -> Result<()> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut depth = 0;
    let mut complete = false;
    loop {
        match reader.read_event().map_err(|_| UNAVAILABLE)? {
            Event::Start(tag) if !complete => {
                let name = tag.local_name();
                if (depth == 0 && name.as_ref() != b"CopyObjectResult") || name.as_ref() == b"Error"
                {
                    return Err(UNAVAILABLE);
                }
                depth += 1;
            }
            Event::End(_) if depth > 0 => {
                depth -= 1;
                complete = depth == 0;
            }
            Event::Eof if complete => return Ok(()),
            Event::Decl(_) if depth == 0 && !complete => (),
            Event::Comment(_) => (),
            Event::Text(_) | Event::GeneralRef(_) | Event::CData(_) if depth > 0 => (),
            Event::Empty(tag) if depth > 0 && tag.local_name().as_ref() != b"Error" => (),
            _ => return Err(UNAVAILABLE),
        }
    }
}

#[test]
fn copy_success_requires_complete_control_document() {
    assert!(verify_copy(br#" <?xml version="1.0"?><CopyObjectResult><ETag>&quot;abcd&quot;</ETag></CopyObjectResult>"#).is_ok());
    for xml in [
        "",
        " ",
        "<Error>SlowDown</Error>",
        "<CopyObjectResult>",
        "<CopyObjectResult><Error/></CopyObjectResult>",
        "<CopyObjectResult></CopyObjectResult><Error/>",
    ] {
        assert!(verify_copy(xml.as_bytes()).is_err());
    }
}

pub struct StorageConfig {
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub virtual_host: bool,
    pub public_base_url: String,
    pub access_key: String,
    pub secret_key: String,
    pub quota_bytes: u64,
    pub total_quota_bytes: Option<u64>,
    pub allow_http: bool,
}

pub struct Storage {
    bucket: Bucket,
    credentials: Credentials,
    client: Client,
    pub(super) public_base: String,
    pub(super) quota: u64,
    pub(super) total_quota: Option<u64>,
    pub(super) slots: Semaphore,
}

fn secret(key: &str) -> Result<String> {
    let path = env::var_os(format!("{key}_FILE")).filter(|s| !s.is_empty());
    let direct = env::var(key).ok().filter(|s| !s.is_empty());
    match (path, direct) {
        (None, Some(value)) => Ok(value),
        (Some(path), None) => {
            let meta = fs::symlink_metadata(&path)?;
            if !meta.is_file() || meta.len() > 1024 || meta.permissions().mode() & 0o077 != 0 {
                return Err(CONFIG);
            }
            Ok(fs::read_to_string(path)?.trim().to_owned())
        }
        _ => Err(CONFIG),
    }
}

fn url(raw: &str) -> Result<Url> {
    let u = Url::parse(raw).map_err(|_| CONFIG)?;
    if !matches!(u.scheme(), "http" | "https")
        || u.host_str().is_none()
        || !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
        || raw.contains(['@', '\\'])
        || raw.chars().any(char::is_whitespace)
    {
        return Err(CONFIG);
    }
    Ok(u)
}

impl Storage {
    pub fn from_env() -> Result<Option<Self>> {
        let Ok(endpoint) = env::var("MEDIA_S3_ENDPOINT") else {
            return Ok(None);
        };
        if endpoint.is_empty() {
            return Ok(None);
        }
        let config = StorageConfig {
            endpoint,
            region: env::var("MEDIA_S3_REGION").unwrap_or_else(|_| "us-east-1".into()),
            bucket: env::var("MEDIA_S3_BUCKET").map_err(|_| CONFIG)?,
            virtual_host: match env::var("MEDIA_S3_STYLE").as_deref().unwrap_or("path") {
                "path" => false,
                "virtual" => true,
                _ => return Err(CONFIG),
            },
            public_base_url: env::var("MEDIA_PUBLIC_BASE_URL").map_err(|_| CONFIG)?,
            access_key: secret("MEDIA_S3_ACCESS_KEY")?,
            secret_key: secret("MEDIA_S3_SECRET_KEY")?,
            quota_bytes: env::var("MEDIA_USER_QUOTA_BYTES")
                .map_or(Ok(2_147_483_648), |s| s.parse().map_err(|_| CONFIG))?,
            total_quota_bytes: env::var("MEDIA_TOTAL_QUOTA_BYTES")
                .ok()
                .filter(|s| !s.is_empty())
                .map(|value| value.parse().map_err(|_| CONFIG))
                .transpose()?,
            allow_http: env::var("MEDIA_S3_ALLOW_HTTP").as_deref() == Ok("1"),
        };
        Self::new(config).map(Some)
    }

    pub fn new(c: StorageConfig) -> Result<Self> {
        let endpoint = url(&c.endpoint)?;
        let base = url(&c.public_base_url)?;
        let component = |s: &str| {
            s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        };
        if endpoint.path() != "/"
            || endpoint.scheme() != "https" && !c.allow_http
            || !(3..=63).contains(&c.bucket.len())
            || !c
                .bucket
                .split('.')
                .all(|s| !s.is_empty() && component(s) && !s.starts_with('-') && !s.ends_with('-'))
            || !component(&c.region)
            || !(1..=64).contains(&c.region.len())
            || !(1..=1 << 50).contains(&c.quota_bytes)
            || c.total_quota_bytes
                .is_some_and(|n| !(1..=1 << 50).contains(&n))
            || [&c.access_key, &c.secret_key]
                .iter()
                .any(|s| s.is_empty() || s.len() > 1024 || s.chars().any(char::is_whitespace))
        {
            return Err(CONFIG);
        }
        let style = if c.virtual_host {
            UrlStyle::VirtualHost
        } else {
            UrlStyle::Path
        };
        Ok(Self {
            bucket: Bucket::new(endpoint, style, c.bucket, c.region).map_err(|_| CONFIG)?,
            credentials: Credentials::new(c.access_key, c.secret_key),
            client: Client::builder()
                .redirect(Policy::none())
                .no_proxy()
                .connect_timeout(Duration::from_secs(2))
                .timeout(Duration::from_secs(6))
                .build()
                .map_err(|_| CONFIG)?,
            public_base: base.as_str().trim_end_matches('/').to_owned(),
            quota: c
                .total_quota_bytes
                .map_or(c.quota_bytes, |limit| limit.min(c.quota_bytes)),
            total_quota: c.total_quota_bytes,
            slots: Semaphore::new(12),
        })
    }

    // CSP only needs the normalized origin. Never include paths, signed
    // parameters or credentials in a console response header.
    pub(crate) fn upload_origin(&self) -> Option<String> {
        let url = self.bucket.base_url();
        (url.scheme() == "https").then(|| url.origin().ascii_serialization())
    }

    // Zero on an enabled store means only the shared capacity applies.
    pub(super) fn member_quota(&self, actor: &crate::policy::Actor) -> u64 {
        if actor.unmetered { 0 } else { self.quota }
    }

    pub(super) fn grant(&self, key: &str, kind: &str, file: &FileMeta) -> Result<PutGrant> {
        let mut put = self.bucket.put_object(Some(&self.credentials), key);
        let headers = file.put_headers().ok_or(super::validation::BAD)?;
        for (k, v) in &headers {
            put.headers_mut().insert(k.as_str(), v.as_str());
        }
        let url = put.sign(PUT_TTL);
        Ok(PutGrant {
            kind: kind.into(),
            url: url.into(),
            headers,
        })
    }

    pub(super) fn download(&self, key: &str, range: &str) -> Result<String> {
        if !key.starts_with("private/") {
            return Err(Error::NOT_FOUND);
        }
        let mut get = self.bucket.get_object(Some(&self.credentials), key);
        get.headers_mut().insert("range", range);
        Ok(get.sign(Duration::from_secs(60)).into())
    }

    async fn head(&self, key: &str, file: &FileMeta) -> Result<String> {
        let mut head = self.bucket.head_object(Some(&self.credentials), key);
        head.headers_mut().insert("x-amz-checksum-mode", "ENABLED");
        let res = self
            .client
            .head(head.sign(CONTROL_TTL))
            .header("x-amz-checksum-mode", "ENABLED")
            .send()
            .await
            .map_err(|_| UNAVAILABLE)?;
        if res.status() == StatusCode::NOT_FOUND {
            return Err(Error::conflict("upload_incomplete"));
        }
        if res.status() != StatusCode::OK {
            return Err(UNAVAILABLE);
        }
        let header = |name: &str| res.headers().get(name).and_then(|v| v.to_str().ok());
        if header("content-length").and_then(|s| s.parse::<u64>().ok()) != Some(file.bytes)
            || header("content-type") != Some(file.mime.as_str())
            || header("x-amz-checksum-sha256")
                != Some(
                    file.put_headers().ok_or(super::validation::BAD)?["x-amz-checksum-sha256"]
                        .as_str(),
                )
            || header("content-encoding").is_some()
        {
            return Err(MISMATCH);
        }
        header("etag")
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .map(str::to_owned)
            .ok_or(MISMATCH)
    }

    // Use an immutable object key that was never writable with the client
    // grant. CopyObject is server-side within one bucket. A Lifecycle rule can
    // delete the entire staging prefix, including all abandoned variants.
    pub(super) async fn publish(&self, source: &str, key: &str, file: &FileMeta) -> Result<String> {
        let etag = self.head(source, file).await?;
        let mut copy = self.bucket.put_object(Some(&self.credentials), key);
        let from = format!("/{}/{source}", self.bucket.name());
        let private = key.starts_with("private/");
        let mut headers = vec![
            ("x-amz-copy-source", from.as_str()),
            ("x-amz-copy-source-if-match", etag.as_str()),
            ("x-amz-checksum-algorithm", "SHA256"),
            ("x-amz-metadata-directive", "REPLACE"),
            ("content-type", file.mime.as_str()),
            (
                "cache-control",
                if private {
                    "private, no-store"
                } else {
                    "public, max-age=86400, immutable"
                },
            ),
        ];
        if private && file.mime == "application/octet-stream" {
            headers.push(("content-disposition", "attachment"));
        }
        for &(k, v) in &headers {
            copy.headers_mut().insert(k, v);
        }
        let mut request = self
            .client
            .put(copy.sign(CONTROL_TTL))
            .header("content-length", "0");
        for (k, v) in headers {
            request = request.header(k, v);
        }
        copy_response(request.send().await.map_err(|_| UNAVAILABLE)?).await?;
        self.head(key, file).await
    }

    pub(super) async fn remove(&self, key: &str) -> Result<()> {
        let delete = self.bucket.delete_object(Some(&self.credentials), key);
        let status = self
            .client
            .delete(delete.sign(CONTROL_TTL))
            .send()
            .await
            .map_err(|_| UNAVAILABLE)?
            .status();
        if !status.is_success() && status != StatusCode::NOT_FOUND {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }
}
