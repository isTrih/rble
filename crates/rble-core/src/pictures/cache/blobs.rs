//! One disposable SQLite file per server/account. The voice and preferences
//! workers never open it. Incremental I/O keeps a 256 MiB movie out of RAM.
use super::{Error, FileMeta, MIB, Path, Result, Sha256, ensure_account, fs};
use rusqlite::{Connection, OpenFlags, blob::ZeroBlob, params};
use sha2::Digest;
use std::{
    io::{self, Read, Write},
    time::Duration,
};

const DATABASE: &str = "media.sqlite";

fn connect(directory: &Path, create: bool) -> Result<Connection> {
    ensure_account(directory, create)?;
    let path = directory.join(DATABASE);
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    match fs::symlink_metadata(&path) {
        Ok(m) if m.is_file() => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound && create => {
            flags |= OpenFlags::SQLITE_OPEN_CREATE;
        }
        _ => return Err(Error::Cache),
    }
    let db = Connection::open_with_flags(path, flags).map_err(|_| Error::Cache)?;
    db.busy_timeout(Duration::from_secs(2))
        .map_err(|_| Error::Cache)?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA cache_size=-512;
        PRAGMA synchronous=NORMAL; PRAGMA secure_delete=FAST;",
    )
    .map_err(|_| Error::Cache)?;
    if create {
        db.execute_batch(
            "PRAGMA auto_vacuum=FULL;
            CREATE TABLE IF NOT EXISTS objects(
                digest TEXT NOT NULL UNIQUE CHECK(length(digest)=64),
                data BLOB NOT NULL
            ) STRICT;",
        )
        .map_err(|_| Error::Cache)?;
    }
    Ok(db)
}

// Verify through the same bounded stream on both ingress and egress. An
// interrupted write rolls back and cannot replace a previously good object.
fn transfer(mut source: impl Read, mut dest: impl Write, meta: &FileMeta) -> Result<()> {
    let mut buf = [0; 64 * 1024];
    let mut hash = Sha256::new();
    let mut left = meta.bytes;
    while left > 0 {
        let n = left.min(buf.len() as u64) as usize;
        source.read_exact(&mut buf[..n])?;
        hash.update(&buf[..n]);
        dest.write_all(&buf[..n])?;
        left -= n as u64;
    }
    if source.read(&mut buf[..1])? != 0 || format!("{:x}", hash.finalize()) != meta.sha256 {
        return Err(Error::Cache);
    }
    Ok(())
}

pub(super) fn put(directory: &Path, meta: &FileMeta, source: impl Read) -> Result<()> {
    if !(1..=256 * MIB).contains(&meta.bytes) {
        return Err(Error::Cache);
    }
    let mut db = connect(directory, true)?;
    let tx = db.transaction().map_err(|_| Error::Cache)?;
    tx.execute(
        "INSERT OR REPLACE INTO objects(digest,data) VALUES(?1, ?2)",
        params![meta.sha256, ZeroBlob(meta.bytes)],
    )
    .map_err(|_| Error::Cache)?;
    let id = tx.last_insert_rowid();
    let mut blob = tx
        .blob_open("main", "objects", "data", id, false)
        .map_err(|_| Error::Cache)?;
    transfer(source, &mut blob, meta)?;
    blob.close().map_err(|_| Error::Cache)?;
    tx.commit().map_err(|_| Error::Cache)
}

pub(super) fn put_file(directory: &Path, meta: &FileMeta, source: &Path) -> Result<()> {
    if !fs::symlink_metadata(source).is_ok_and(|m| m.is_file() && m.len() == meta.bytes) {
        return Err(Error::Cache);
    }
    put(directory, meta, fs::File::open(source)?)
}

pub(super) fn get(directory: &Path, meta: &FileMeta, dest: impl Write) -> Result<()> {
    let mut db = connect(directory, false)?;
    let tx = db.transaction().map_err(|_| Error::Cache)?;
    let id: i64 = tx
        .query_row(
            "SELECT rowid FROM objects WHERE digest=?1 AND length(data)=?2",
            params![
                meta.sha256,
                i64::try_from(meta.bytes).map_err(|_| Error::Cache)?
            ],
            |row| row.get(0),
        )
        .map_err(|_| Error::Cache)?;
    let blob = tx
        .blob_open("main", "objects", "data", id, true)
        .map_err(|_| Error::Cache)?;
    transfer(blob, dest, meta)
}

pub(super) fn bytes(directory: &Path, clear: bool) -> Result<u64> {
    match fs::symlink_metadata(directory.join(DATABASE)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Ok(m) if m.is_file() => (),
        _ => return Err(Error::Cache),
    }
    let db = connect(directory, false)?;
    if clear {
        db.execute("DELETE FROM objects", [])
            .map_err(|_| Error::Cache)?;
    }
    db.query_row(
        "SELECT coalesce(sum(length(data)),0) FROM objects",
        [],
        |row| row.get::<_, i64>(0),
    )
    .map(|bytes| bytes.max(0) as u64)
    .map_err(|_| Error::Cache)
}
