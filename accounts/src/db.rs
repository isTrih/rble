use crate::{
    Error, Result, events, policy,
    security::{Passwords, digest, random_key, valid_code},
};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Semaphore, watch};

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/001_identity.sql"),
    include_str!("../migrations/002_connections.sql"),
    include_str!("../migrations/003_realtime.sql"),
    include_str!("../migrations/004_channels.sql"),
    include_str!("../migrations/005_directory.sql"),
    include_str!("../migrations/006_remember.sql"),
    include_str!("../migrations/007_channel_jobs.sql"),
    include_str!("../migrations/008_media.sql"),
    include_str!("../migrations/009_attachments.sql"),
    include_str!("../migrations/010_community.sql"),
    include_str!("../migrations/011_inbox.sql"),
    include_str!("../migrations/012_files.sql"),
    include_str!("../migrations/013_voice_quality.sql"),
    include_str!("../migrations/014_client_config.sql"),
    include_str!("../migrations/015_extensions.sql"),
    include_str!("../migrations/016_release_catalog.sql"),
    include_str!("../migrations/017_channel_history.sql"),
    include_str!("../migrations/018_member_media.sql"),
    include_str!("../migrations/019_voice_control.sql"),
    include_str!("../migrations/020_client_platform.sql"),
    include_str!("../migrations/021_role_cosmetics.sql"),
    include_str!("../migrations/022_profile_covers.sql"),
    include_str!("../migrations/023_channel_icons.sql"),
];
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Startup {
    Initialize,
    Existing,
    ImportLegacy,
}
pub struct Seed {
    pub code: String,
    pub uses: u32,
    pub hours: u32,
}

pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock before epoch")
        .as_secs() as i64
}
fn private_file(path: &Path, content: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new();
    file.write(true).create_new(true);
    #[cfg(unix)]
    file.mode(0o600);
    let mut f = file.open(path)?;
    f.write_all(content)?;
    f.sync_all()?;
    Ok(())
}
fn migrate(
    db: &mut Connection,
    mode: Startup,
    bootstrap: Option<&str>,
    seed: Option<Seed>,
) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let stamp = now();
    match (version, mode) {
        (1.., Startup::Existing) if version <= MIGRATIONS.len() as i64 => {}
        (0, Startup::Initialize | Startup::ImportLegacy) => {
            if mode == Startup::ImportLegacy {
                if tx.prepare("SELECT 1 FROM sqlite_schema WHERE type IN ('view','trigger')
                    OR (type='table' AND name NOT IN ('accounts','invites','sessions','resets','audit')
                    AND name NOT LIKE 'sqlite_%')")?.exists([])? {
                    return Err(Error::conflict("unexpected_legacy_schema"));
                }
                if tx.prepare("PRAGMA foreign_key_check")?.exists([])? {
                    return Err(Error::bad("legacy_data_invalid"));
                }
                tx.execute_batch(
                    "ALTER TABLE accounts RENAME TO legacy_accounts;
                   ALTER TABLE invites RENAME TO legacy_invites;
                   ALTER TABLE sessions RENAME TO legacy_sessions;
                   ALTER TABLE resets RENAME TO legacy_resets;
                   ALTER TABLE audit RENAME TO legacy_audit;",
                )?;
            }
        }
        _ => return Err(Error::conflict("unsupported_schema")),
    }
    for (index, sql) in MIGRATIONS.iter().enumerate() {
        let id = index as i64 + 1;
        if id <= version {
            let expected: String = tx.query_row(
                "SELECT checksum FROM schema_migrations WHERE version=?",
                [id],
                |r| r.get(0),
            )?;
            if expected != digest(sql) {
                return Err(Error::conflict("schema_mismatch"));
            }
            continue;
        }
        tx.execute_batch(sql)?;
        tx.execute(
            "INSERT INTO schema_migrations VALUES(?,?,?)",
            params![id, digest(sql), stamp],
        )?;
        if id == 1 {
            policy::seed(&tx)?;
            if mode == Startup::ImportLegacy {
                import_legacy(&tx, stamp)?;
            }
            if let Some(code) = bootstrap {
                tx.execute("INSERT INTO invites(digest,label,source,max_uses,created_at) VALUES(?,'bootstrap','bootstrap',1,?)",params![digest(code),stamp])?;
            }
        }
    }
    if tx.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?
        != MIGRATIONS.len() as i64
    {
        return Err(Error::conflict("schema_mismatch"));
    }
    if let Some(seed) = seed {
        valid_code(&seed.code)?;
        if !(1..=1000).contains(&seed.uses) || !(1..=8760).contains(&seed.hours) {
            return Err(Error::bad("invalid_seed"));
        }
        tx.execute(
            "INSERT INTO invites(digest,label,source,max_uses,expires_at,created_at)
            VALUES(?,'environment','environment',?,?,?) ON CONFLICT(digest) DO NOTHING",
            params![
                digest(seed.code),
                seed.uses,
                stamp + i64::from(seed.hours) * 3600,
                stamp
            ],
        )?;
    }
    if tx.prepare("PRAGMA foreign_key_check")?.exists([])? {
        return Err(Error::STORAGE);
    }
    tx.commit()?;
    Ok(())
}

fn import_legacy(db: &Connection, stamp: i64) -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};
    db.execute_batch("INSERT INTO accounts(id,username,login,nickname,disabled,auth_revision,created_at,last_login)
        SELECT id,username,login,username,disabled,revision+1,created_at,last_login FROM legacy_accounts;
        INSERT INTO user_roles SELECT id,2 FROM legacy_accounts WHERE role='admin';
        INSERT INTO invites(id,digest,label,source,max_uses,used,expires_at,revoked_at,created_at)
        SELECT id,hash,label,source,max_uses,used,expires_at,CASE WHEN revoked THEN created_at END,created_at FROM legacy_invites WHERE source!='bootstrap';
        INSERT INTO invite_uses(account,invite,used_at)
        SELECT actor,target,at FROM legacy_audit WHERE action='register';")?;
    if db
        .prepare(
            "SELECT 1 FROM invites WHERE length(digest)!=64 OR digest GLOB '*[^0-9a-f]*'
        OR used != (SELECT count(*) FROM invite_uses WHERE invite=invites.id)",
        )?
        .exists([])?
    {
        return Err(Error::bad("legacy_data_invalid"));
    }
    {
        let mut records =
            db.prepare("SELECT id,username,login,role,salt,digest FROM legacy_accounts")?;
        let mut rows = records.query([])?;
        while let Some(r) = rows.next()? {
            let salt: Vec<u8> = r.get(4)?;
            let proof: Vec<u8> = r.get(5)?;
            let name: String = r.get(1)?;
            if salt.len() != 16
                || proof.len() != 32
                || !matches!(r.get::<_, String>(3)?.as_str(), "admin" | "user")
                || crate::security::username(&name)? != r.get::<_, String>(2)?
            {
                return Err(Error::bad("legacy_data_invalid"));
            }
            let phc = [
                "$argon2id$v=19$m=19456,t=2,p=1",
                &STANDARD_NO_PAD.encode(salt),
                &STANDARD_NO_PAD.encode(proof),
            ]
            .join("$");
            db.execute(
                "INSERT INTO credentials VALUES(?,?)",
                params![r.get::<_, i64>(0)?, phc],
            )?;
        }
    }
    db.execute("INSERT INTO audit_log(id,at,actor,action,target,request_id) SELECT id,at,actor,action,target,'legacy-'||id FROM legacy_audit",[])?;
    db.execute_batch("DROP TABLE legacy_sessions;DROP TABLE legacy_resets;DROP TABLE legacy_accounts;DROP TABLE legacy_invites;DROP TABLE legacy_audit;")?;
    events::record(
        db,
        stamp,
        None,
        "registry.imported",
        0,
        None,
        serde_json::json!({}),
    )
}

#[derive(Clone)]
pub struct Service {
    pub(crate) started: std::time::Instant,
    pub(crate) unmetered_members: bool,
    pub(crate) extensions: Arc<crate::extensions::Runtime>,
    pub(crate) media: Option<Arc<crate::Storage>>,
    pub(crate) regions: Arc<std::sync::RwLock<Option<Arc<crate::RegionDb>>>>,
    pub(crate) voice_heartbeat: Arc<std::sync::atomic::AtomicI64>,
    conn: Arc<tokio::sync::Mutex<Connection>>,
    db_slots: Arc<Semaphore>,
    pub(crate) passwords: Passwords,
    pub(crate) changes: watch::Sender<i64>,
    pub(crate) bootstrap: Arc<PathBuf>,
    pub(crate) online: Arc<Mutex<std::collections::HashMap<i64, usize>>>,
}

impl Service {
    /// Initialization and import are explicit offline operations.
    pub fn open(path: &Path, private: &Path, mode: Startup, seed: Option<Seed>) -> Result<Self> {
        let bootstrap = private.join("first-admin.invite");
        if mode != Startup::Existing {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(private)?;
            let meta = private.symlink_metadata()?;
            if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
                return Err(Error::bad("directory_not_private"));
            }
        }
        // Build fresh databases privately in the destination directory. Bad seed
        // configuration must not leave an empty file that blocks the next init.
        let fresh = if mode == Startup::Initialize {
            if path.try_exists()? {
                return Err(Error::conflict("already_initialized"));
            }
            Some(tempfile::NamedTempFile::new_in(
                path.parent().ok_or(Error::STORAGE)?,
            )?)
        } else {
            None
        };
        let source = fresh.as_ref().map_or(path, tempfile::NamedTempFile::path);
        if !source.symlink_metadata()?.file_type().is_file() {
            return Err(Error::STORAGE);
        }
        #[cfg(unix)]
        if source.metadata()?.permissions().mode() & 0o077 != 0 {
            return Err(Error::bad("database_not_private"));
        }
        let mut db = Connection::open_with_flags(
            source,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.busy_timeout(Duration::from_millis(1200))?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL; PRAGMA secure_delete=ON;")?;
        let will_bootstrap = match mode {
            Startup::Existing => false,
            Startup::Initialize => true,
            Startup::ImportLegacy => !db
                .prepare("SELECT 1 FROM accounts WHERE role='admin' AND disabled=0")?
                .exists([])?,
        };
        let code = will_bootstrap.then(random_key);
        if let Some(code) = &code {
            private_file(&bootstrap, code.as_bytes())?;
        }
        if let Err(e) = migrate(&mut db, mode, code.as_deref(), seed) {
            if will_bootstrap {
                let _ = fs::remove_file(&bootstrap);
            }
            return Err(e);
        }
        if let Some(file) = fresh {
            drop(db);
            if file.persist_noclobber(path).is_err() {
                let _ = fs::remove_file(&bootstrap);
                return Err(Error::STORAGE);
            }
            fs::File::open(path.parent().ok_or(Error::STORAGE)?)?.sync_all()?;
            return Self::open(path, private, Startup::Existing, None);
        }
        db.pragma_update(None, "journal_mode", "WAL")?;
        if db.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))? != "ok" {
            return Err(Error::STORAGE);
        }
        crate::voice::moves::init(&db)?;
        let (changes, _) = watch::channel(events::latest(&db)?);
        Ok(Self {
            started: std::time::Instant::now(),
            unmetered_members: false,
            extensions: Default::default(),
            media: None,
            regions: Default::default(),
            voice_heartbeat: Default::default(),
            conn: Arc::new(tokio::sync::Mutex::new(db)),
            db_slots: Arc::new(Semaphore::new(512)),
            passwords: Passwords::new(),
            changes,
            bootstrap: Arc::new(bootstrap),
            online: Default::default(),
        })
    }

    /// Private communities can opt out of member metering. This never
    /// changes authentication, permissions, or shared storage capacity.
    pub fn with_unmetered_members(mut self, enabled: bool) -> Self {
        self.unmetered_members = enabled;
        self
    }

    async fn execute<T: Send + 'static>(
        &self,
        op: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let slot = self
            .db_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::BUSY)?;
        // Wait asynchronously for the sole SQLite connection. A burst of
        // notifications must not park one blocking worker per listener.
        let mut db =
            tokio::time::timeout(Duration::from_millis(900), self.conn.clone().lock_owned())
                .await
                .map_err(|_| Error::BUSY)?;
        tokio::task::spawn_blocking(move || {
            let _slot = slot;
            op(&mut db)
        })
        .await
        .map_err(|_| Error::INTERNAL)?
    }
    pub(crate) async fn read<T: Send + 'static>(
        &self,
        op: impl FnOnce(&Connection, i64) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.execute(move |db| op(db, now())).await
    }
    pub(crate) async fn write<T: Send + 'static>(
        &self,
        op: impl FnOnce(&Connection, i64) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let changes = self.changes.clone();
        self.execute(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let result = op(&tx, now())?;
            let cursor = events::latest(&tx)?;
            tx.commit()?;
            changes.send_if_modified(|old| {
                if *old < cursor {
                    *old = cursor;
                    true
                } else {
                    false
                }
            });
            Ok(result)
        })
        .await
    }
}
