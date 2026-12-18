//! CLI and long-lived service use the same 15-day version check. All IO in
//! this module runs in a blocking task. No secret URL is ever formatted.
use rble_accounts::{Error, RegionDb, Result, Service};
use reqwest::{Url, blocking::Client, redirect::Policy};
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{OpenOptionsExt, symlink},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;
use zip::ZipArchive;

const INTERVAL: Duration = Duration::from_secs(15 * 86400);
const RETRY: Duration = Duration::from_secs(86400);
const MAX_FILE: u64 = 100 * 1024 * 1024;
const DOWNLOAD_PATH: &str = "/api/communityIpAuthorization/communityIpDbFile";
const VERSION_PATH: &str = "/api/communityIpVersions/getLatestVersion";
const NAMES: [&str; 2] = ["cz88_public_v4.czdb", "cz88_public_v6.czdb"];
const BAD_ARCHIVE: Error = Error::bad("invalid_czdb_archive");
const BAD_URL: Error = Error::bad("invalid_czdb_download_url");
const NETWORK: Error = Error::bad("cz88_network_error");
const AUTH: Error = Error::bad("cz88_authorization_failed");
const VERSION: Error = Error::bad("invalid_cz88_version");

fn secret(name: &str) -> Result<Option<Zeroizing<String>>> {
    let file = env::var_os(format!("{name}_FILE")).filter(|v| !v.is_empty());
    let value = if let Some(path) = file {
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_file() || meta.len() > 4096 {
            return Err(Error::bad("invalid_secret_file"));
        }
        fs::read_to_string(path)?
    } else {
        env::var(name).unwrap_or_default()
    };
    let text = Zeroizing::new(value);
    Ok((!text.trim().is_empty()).then(|| Zeroizing::new(text.trim().into())))
}
fn key() -> Result<Zeroizing<String>> {
    secret("CZDB_KEY")?.ok_or(Error::bad("missing_czdb_key"))
}
fn current() -> PathBuf {
    super::dir("CZDB_DIR", "/czdb/current")
}
pub fn open() -> Result<RegionDb> {
    // Resolve the single pointer once. A concurrent update cannot mix file versions.
    RegionDb::open(&current().canonicalize()?, key()?)
}

fn authorization(input: &str) -> Result<Zeroizing<String>> {
    let url = Url::parse(input).map_err(|_| BAD_URL)?;
    if url.scheme() != "https"
        || !matches!(url.host_str(), Some("www.cz88.net" | "cz88.net"))
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != DOWNLOAD_PATH
        || url.fragment().is_some()
    {
        return Err(BAD_URL);
    }
    let mut values = url.query_pairs().filter(|(k, _)| k == "key");
    let (_, v) = values.next().ok_or(BAD_URL)?;
    if values.next().is_some() || v.is_empty() || v.len() > 512 {
        return Err(BAD_URL);
    }
    Ok(Zeroizing::new(v.into_owned()))
}
fn download_key() -> Result<Zeroizing<String>> {
    if let Some(url) = secret("CZDB_DOWNLOAD_URL")? {
        return authorization(&url);
    }
    secret("CZDB_DOWNLOAD_KEY")?.ok_or(Error::bad("missing_czdb_download_authorization"))
}
pub fn enabled() -> bool {
    [
        "CZDB_DOWNLOAD_URL",
        "CZDB_DOWNLOAD_KEY",
        "CZDB_DOWNLOAD_URL_FILE",
        "CZDB_DOWNLOAD_KEY_FILE",
    ]
    .iter()
    .any(|k| env::var_os(k).is_some_and(|s| !s.is_empty()))
}
fn now_ms() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::INTERNAL)?
        .as_millis()
        .try_into()
        .map_err(|_| Error::INTERNAL)
}
fn valid_version(s: &str) -> bool {
    s.len() == 9 && s.starts_with('v') && s.as_bytes()[1..].iter().all(u8::is_ascii_digit)
}

#[derive(Serialize, Deserialize)]
struct Check {
    at: u64,
    version: String,
}
impl Check {
    fn remaining(&self, now: u64, loaded: &str) -> Option<Duration> {
        if self.version != loaded {
            return None;
        }
        let age = Duration::from_millis(now.checked_sub(self.at)?);
        INTERVAL.checked_sub(age).filter(|v| !v.is_zero())
    }
    fn save(&self, root: &Path) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(root)?;
        tmp.write_all(&serde_json::to_vec(self)?)?;
        tmp.as_file().sync_all()?;
        tmp.persist(root.join("checked.json"))
            .map_err(|_| Error::STORAGE)?;
        File::open(root)?.sync_all()?;
        Ok(())
    }
}
fn extract(file: File, folder: &Path) -> Result<()> {
    if file.metadata()?.len() > MAX_FILE {
        return Err(BAD_ARCHIVE);
    }
    let mut zip = ZipArchive::new(file).map_err(|_| BAD_ARCHIVE)?;
    if !(2..=64).contains(&zip.len()) {
        return Err(BAD_ARCHIVE);
    }
    let mut seen = [false; 2];
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|_| BAD_ARCHIVE)?;
        let Some(path) = entry.enclosed_name() else {
            return Err(BAD_ARCHIVE);
        };
        let Some(index) = NAMES
            .iter()
            .position(|name| path.file_name() == Some(name.as_ref()))
        else {
            continue;
        };
        let size = entry.size();
        if seen[index] || !(1..=MAX_FILE).contains(&size) || entry.is_symlink() || entry.is_dir() {
            return Err(BAD_ARCHIVE);
        }
        // Never join an untrusted entry name to any filesystem path.
        let mut output = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(folder.join(NAMES[index]))?;
        let written = std::io::copy(&mut (&mut entry).take(size + 1), &mut output)
            .map_err(|_| BAD_ARCHIVE)?;
        if written != size {
            return Err(BAD_ARCHIVE);
        }
        output.sync_all()?;
        seen[index] = true;
    }
    if !seen.into_iter().all(|v| v) {
        return Err(BAD_ARCHIVE);
    }
    Ok(())
}

#[derive(Deserialize)]
struct VersionReply {
    code: i64,
    #[serde(default)]
    success: bool,
    #[serde(default)]
    data: serde_json::Value,
}
fn version_reply(raw: &[u8]) -> Result<String> {
    let reply: VersionReply = serde_json::from_slice(raw).map_err(|_| VERSION)?;
    match reply.code {
        5101 => Err(AUTH),
        200 if reply.success => reply
            .data
            .as_str()
            .filter(|v| valid_version(v))
            .map(String::from)
            .ok_or(VERSION),
        _ => Err(Error::bad("cz88_request_rejected")),
    }
}
struct Provider {
    client: Client,
    query: Zeroizing<String>,
}
impl Provider {
    fn new() -> Result<Self> {
        let client = Client::builder()
            .redirect(Policy::none())
            .https_only(true)
            .no_proxy()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|_| NETWORK)?;
        Ok(Self {
            client,
            query: download_key()?,
        })
    }
    fn request(&self, download: bool) -> Result<reqwest::blocking::Response> {
        let (host, path) = if download {
            ("www.cz88.net", DOWNLOAD_PATH)
        } else {
            ("cz88.net", VERSION_PATH)
        };
        let mut url = Url::parse(&format!("https://{host}{path}")).map_err(|_| BAD_URL)?;
        if download {
            url.query_pairs_mut().append_pair("fn", "czdb");
        }
        url.query_pairs_mut().append_pair("key", &self.query);
        let response = self.client.get(url).send().map_err(|_| NETWORK)?;
        if !response.status().is_success() {
            return Err(NETWORK);
        }
        Ok(response)
    }
    fn latest(&self) -> Result<String> {
        let mut bytes = Vec::new();
        self.request(false)?
            .take(65537)
            .read_to_end(&mut bytes)
            .map_err(|_| NETWORK)?;
        if bytes.len() > 65536 {
            return Err(VERSION);
        }
        version_reply(&bytes)
    }
    fn fetch(&self, dir: &Path) -> Result<File> {
        let response = self.request(true)?;
        let size = response.content_length();
        if size.is_some_and(|n| n > MAX_FILE) {
            return Err(BAD_ARCHIVE);
        }
        let mut file = tempfile::tempfile_in(dir)?;
        let mut limited = response.take(MAX_FILE + 1);
        let mut head = [0; 4];
        limited.read_exact(&mut head).map_err(|_| NETWORK)?;
        if &head != b"PK\x03\x04" {
            let mut data = head.to_vec();
            limited
                .take(65536)
                .read_to_end(&mut data)
                .map_err(|_| NETWORK)?;
            return Err(version_reply(&data).err().unwrap_or(BAD_ARCHIVE));
        }
        file.write_all(&head)?;
        let n = 4 + std::io::copy(&mut limited, &mut file).map_err(|_| NETWORK)?;
        if n > MAX_FILE || size.is_some_and(|v| v != n) {
            return Err(BAD_ARCHIVE);
        }
        Ok(file)
    }
}

pub enum Action {
    Scheduled,
    Force,
    Archive(PathBuf, Option<String>),
}
enum Source {
    Archive(PathBuf),
    Remote(Provider),
}
pub struct Outcome {
    db: Option<RegionDb>,
    pub message: &'static str,
    next: Duration,
}
fn action(root: &Path, loaded: Option<&str>, action: Action) -> Result<Outcome> {
    let now = now_ms()?;
    let pointer = root.join("current");
    let disk = fs::read_to_string(pointer.join("VERSION")).ok();
    let actual = disk.as_deref().map(str::trim);
    let same = loaded.filter(|v| Some(*v) == actual);
    let metadata = fs::read(root.join("checked.json"))
        .ok()
        .and_then(|v| serde_json::from_slice::<Check>(&v).ok());
    if matches!(action, Action::Scheduled)
        && let (Some(version), Some(last)) = (same, metadata)
        && let Some(next) = last.remaining(now, version)
    {
        return Ok(Outcome {
            db: None,
            next,
            message: "CZ88 checked within 15 days. No network request.",
        });
    }
    let (version, source) = match action {
        Action::Archive(path, version) => {
            if version.as_deref().is_some_and(|v| !valid_version(v)) {
                return Err(VERSION);
            }
            (
                version.unwrap_or_else(|| format!("offline-{now}")),
                Source::Archive(path),
            )
        }
        _ => {
            let provider = Provider::new()?;
            let version = provider.latest()?;
            if actual.is_some_and(|old| valid_version(old) && old > version.as_str()) {
                return Err(Error::bad("cz88_version_rollback"));
            }
            (version, Source::Remote(provider))
        }
    };
    if same == Some(&version) {
        Check { at: now, version }.save(root)?;
        return Ok(Outcome {
            db: None,
            next: INTERVAL,
            message: "CZ88 current version verified. No download.",
        });
    }
    if actual == Some(&version)
        && let Ok(db) = RegionDb::open(&pointer.canonicalize()?, key()?)
    {
        Check { at: now, version }.save(root)?;
        return Ok(Outcome {
            db: Some(db),
            next: INTERVAL,
            message: "CZ88 reloaded from disk. No download.",
        });
    }
    let dir = tempfile::Builder::new()
        .prefix(".incoming-")
        .tempdir_in(root)?;
    let stage = dir.path().join("db");
    fs::create_dir(&stage)?;
    fs::set_permissions(&stage, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    let archive = match source {
        Source::Archive(path) => File::open(path)?,
        Source::Remote(provider) => provider.fetch(root)?,
    };
    extract(archive, &stage)?;
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(stage.join("VERSION"))?;
    writeln!(file, "{version}")?;
    file.sync_all()?;
    let db = RegionDb::open(&stage, key()?)?;
    let release = format!("{version}-{:016x}", rand::random::<u64>());
    File::open(&stage)?.sync_all()?;
    fs::rename(&stage, root.join(&release))?;
    let link = dir.path().join("current");
    symlink(&release, &link)?;
    fs::rename(link, pointer)?;
    // Activation has committed. A full disk must not leave the service on the old tables.
    let next = if (Check { at: now, version }).save(root).is_ok() {
        INTERVAL
    } else {
        eprintln!("CZ88 check timestamp not persisted. Retrying later.");
        RETRY
    };
    Ok(Outcome {
        db: Some(db),
        next,
        message: "CZ88 IPv4 and IPv6 verified and activated.",
    })
}
pub fn update(active: Option<String>, request: Action) -> Result<Outcome> {
    let pointer = current();
    if pointer.file_name() != Some("current".as_ref()) {
        return Err(Error::bad("czdb_expected_current_directory"));
    }
    let root = pointer
        .parent()
        .ok_or(Error::bad("invalid_czdb_directory"))?;
    super::private_dir(root)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(root.join(".update.lock"))?;
    lock.try_lock().map_err(|_| Error::BUSY)?;
    action(root, active.as_deref(), request)
}
pub async fn schedule(service: Service) {
    loop {
        let active = service.region_version();
        let result = tokio::task::spawn_blocking(move || update(active, Action::Scheduled)).await;
        let delay = match result {
            Ok(Ok(result)) => {
                if let Some(db) = result.db {
                    if service.set_region_db(db).is_err() {
                        eprintln!("CZ88 reload rejected");
                        return;
                    }
                    println!("CZ88 IPv4 and IPv6 refreshed in memory.");
                }
                result.next
            }
            Ok(Err(error)) => {
                eprintln!(
                    "CZ88 update deferred ({}). Previous data retained.",
                    error.code
                );
                RETRY
            }
            Err(_) => {
                eprintln!("CZ88 task failed. Previous data retained.");
                RETRY
            }
        };
        tokio::time::sleep(delay).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::{ZipWriter, write::SimpleFileOptions};

    #[test]
    fn refresh_window_is_persistent_and_expires_at_fifteen_days() {
        let stamp = Check {
            at: 200,
            version: "v20261218".into(),
        };
        let end = 200 + 15 * 86_400_000;
        assert_eq!(stamp.remaining(200, &stamp.version), Some(INTERVAL));
        assert_eq!(
            stamp.remaining(end - 1, &stamp.version),
            Some(Duration::from_millis(1))
        );
        for t in [199, end, end + 1] {
            assert_eq!(stamp.remaining(t, &stamp.version), None);
        }
        assert_eq!(stamp.remaining(201, "v20261217"), None);
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("current");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("VERSION"), &stamp.version).unwrap();
        // A duplicate version never opens even a missing download.
        let result = action(
            tmp.path(),
            Some(&stamp.version),
            Action::Archive(tmp.path().join("missing"), Some(stamp.version.clone())),
        )
        .unwrap();
        assert!(result.db.is_none() && result.message.contains("No download"));
        let result = action(tmp.path(), Some(&stamp.version), Action::Scheduled).unwrap();
        assert!(result.next <= INTERVAL && result.message.contains("No network"));
    }

    #[test]
    fn only_accept_official_https_endpoints_and_valid_version_replies() {
        let host = "www.cz88.net";
        let url = format!("https://{host}{DOWNLOAD_PATH}?fn=czdb&key=fake");
        assert!(authorization(&url).is_ok());
        for value in [
            url.replace("https:", "http:"),
            url.replace(host, "cz88.net.invalid"),
            url.replace(host, "other@www.cz88.net"),
            url.replace(host, "www.cz88.net:444"),
            url.replace(DOWNLOAD_PATH, VERSION_PATH),
            url.replace("fake", ""),
            format!("{url}&key=extra"),
            format!("{url}#fragment"),
        ] {
            assert_eq!(authorization(&value).unwrap_err().code, BAD_URL.code);
        }
        assert_eq!(
            version_reply(br#"{"code":200,"success":true,"data":"v20261218"}"#).unwrap(),
            "v20261218"
        );
        assert_eq!(
            version_reply(br#"{"code":5101,"data":{"reason":"invalid"}}"#)
                .unwrap_err()
                .code,
            AUTH.code
        );
        for bytes in [
            r#"{"code":200,"success":true,"data":"../etc/passwd"}"#,
            r#"{"code":200,"success":false,"data":"v20261218"}"#,
            "<html>",
        ] {
            assert!(version_reply(bytes.as_bytes()).is_err());
        }
    }

    fn fixture(entries: &[&str]) -> File {
        let mut zip = ZipWriter::new(tempfile::tempfile().unwrap());
        for name in entries {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(b"fixture").unwrap();
        }
        zip.finish().unwrap()
    }
    #[test]
    fn archives_are_bounded_and_only_expected_entries_are_extracted() {
        let tmp = tempfile::tempdir().unwrap();
        extract(
            fixture(&[NAMES[0], "bundle/cz88_public_v6.czdb", "unused"]),
            tmp.path(),
        )
        .unwrap();
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
        for entries in [
            &["../cz88_public_v4.czdb", NAMES[1]][..],
            &[NAMES[0], "unused"],
            &[NAMES[0], NAMES[1], "extra/cz88_public_v4.czdb"],
        ] {
            let tmp = tempfile::tempdir().unwrap();
            assert_eq!(
                extract(fixture(entries), tmp.path()).unwrap_err().code,
                BAD_ARCHIVE.code
            );
        }
    }
    #[test]
    fn invalid_update_retains_previous_pointer_and_timestamp() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join("old")).unwrap();
        fs::write(root.join("old/VERSION"), "v20261218").unwrap();
        symlink("old", root.join("current")).unwrap();
        let archive = root.join("bad.zip");
        fs::write(&archive, b"truncated").unwrap();
        fs::write(root.join("checked.json"), b"before").unwrap();
        assert!(
            action(
                root,
                Some("v20261218"),
                Action::Archive(archive, Some("v20261219".into()))
            )
            .is_err()
        );
        assert_eq!(
            fs::read_link(root.join("current")).unwrap(),
            Path::new("old")
        );
        assert_eq!(fs::read(root.join("checked.json")).unwrap(), b"before");
        assert_eq!(fs::read_dir(root).unwrap().count(), 4);
    }
}
