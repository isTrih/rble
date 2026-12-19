//! Folder metadata and short-lived, byte-range scoped GETs. The account
//! service never accepts a file stream, including when a client resumes.
use super::{OFF, Storage};
use crate::{
    Error, Result, directory, events,
    policy::{Actor, Permissions as P},
};
use rble_protocol::media::{ChannelFile, DOWNLOAD_CHUNK, Download, FilePage, Folder};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Browse {
    instance: Option<String>,
    before: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Part {
    pub offset: u64,
}

fn access(db: &Connection, now: i64, a: &Actor, key: &str) -> Result<Folder> {
    let (channel, name, guarded): (u32, String, bool) = db
        .prepare_cached(
            "SELECT channel,coalesce(nullif(nickname,''),native_name),native_guard
        FROM channels WHERE instance=? AND server=1 AND NOT archived",
        )?
        .query_row([key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    let gate = directory::gate(db, now, a, channel, key, guarded)?;
    if !gate.browse || !gate.permissions.contains(P::CHANNEL_VIEW) {
        return Err(Error::NOT_FOUND);
    }
    Ok(Folder {
        channel,
        name,
        count: 0,
        instance: key.into(),
        can_upload: gate.permissions.contains(P::FILES_UPLOAD),
    })
}

fn folder(db: &Connection, now: i64, a: &Actor, key: &str) -> Result<Folder> {
    let mut dir = access(db, now, a, key)?;
    dir.count = db
        .prepare_cached(
            "SELECT count(*) FROM channel_files f JOIN upload_intents u ON f.upload_id=u.id
        WHERE f.instance=? AND u.state='confirmed'",
        )?
        .query_row([key], |r| r.get(0))?;
    Ok(dir)
}

pub(super) fn authorize(db: &Connection, now: i64, a: &Actor, key: &str) -> Result<()> {
    let dir = access(db, now, a, key)?;
    if !dir.can_upload {
        return Err(Error::FORBIDDEN);
    }
    Ok(())
}

pub(super) fn can_reuse(db: &Connection, now: i64, a: &Actor, upload: i64) -> Result<bool> {
    let mut stmt =
        db.prepare_cached("SELECT DISTINCT instance FROM channel_files WHERE upload_id=?")?;
    for key in stmt.query_map([upload], |r| r.get::<_, String>(0))? {
        match access(db, now, a, &key?) {
            Ok(_) => return Ok(true),
            Err(e) if e.status == Error::NOT_FOUND.status => (),
            Err(e) => return Err(e),
        }
    }
    Ok(false)
}

pub(super) fn add(
    db: &Connection,
    now: i64,
    a: &Actor,
    key: &str,
    upload: i64,
    name: &str,
    reused: bool,
) -> Result<()> {
    let changed = db.execute(
        "INSERT INTO channel_files(instance,upload_id,name,created_at)
        VALUES(?,?,?,?) ON CONFLICT(instance,upload_id,name) DO NOTHING",
        params![key, upload, name, now],
    )?;
    if changed == 0 {
        return Ok(());
    }
    if !a.unmetered {
        // Count logical links too. A tiny file reused under thousands of names
        // must not bypass the metadata and notification budget.
        let (total, recent): (u32, u32) = db
            .prepare_cached(
                "SELECT count(*),count(*) FILTER (WHERE f.created_at>?2)
        FROM upload_intents u JOIN channel_files f ON f.upload_id=u.id
        WHERE u.owner=?1 AND u.state IN ('pending','publishing','confirmed')",
            )?
            .query_row(params![a.id, now - 60], |r| Ok((r.get(0)?, r.get(1)?)))?;
        if total > 4096 || recent > 20 {
            return Err(Error::RATE);
        }
    }
    if reused {
        notify(db, now, a, key, upload, "file.added")?
    }
    Ok(())
}

pub(crate) fn list(
    db: &Connection,
    now: i64,
    a: &Actor,
    q: Browse,
    storage: Option<&Storage>,
) -> Result<Value> {
    storage.ok_or(OFF)?;
    let mut page = FilePage {
        folders: vec![],
        current: None,
        files: vec![],
        before: None,
    };
    if let Some(key) = q.instance {
        let dir = folder(db, now, a, &key)?;
        if q.before.is_some_and(|n| n <= 0) {
            return Err(Error::bad("invalid_cursor"));
        }
        let mut stmt=db.prepare_cached("SELECT f.id,f.name,u.bytes,f.created_at,a.nickname,
          json_extract(u.request,'$.primary.sha256'),u.owner FROM channel_files f
          JOIN upload_intents u ON u.id=f.upload_id AND u.state='confirmed'
          JOIN accounts a ON u.owner=a.id WHERE f.instance=? AND f.id<? ORDER BY f.id DESC LIMIT 65")?;
        page.files = stmt
            .query_map(params![key, q.before.unwrap_or(i64::MAX)], |r| {
                Ok(ChannelFile {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    bytes: r.get::<_, i64>(2)? as u64,
                    created_at: r.get(3)?,
                    uploader: r.get(4)?,
                    sha256: r.get(5)?,
                    can_delete: a.permissions.contains(P::MEDIA_MANAGE)
                        || (dir.can_upload && a.id == r.get::<_, i64>(6)?),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        if page.files.len() > 64 {
            page.files.pop();
            page.before = page.files.last().map(|v| v.id);
        }
        page.current = Some(dir);
    } else {
        if q.before.is_some() {
            return Err(Error::bad("invalid_cursor"));
        }
        let mut stmt = db.prepare_cached(
            "SELECT instance FROM channels WHERE server=1 AND NOT archived ORDER BY channel",
        )?;
        for key in stmt.query_map([], |r| r.get::<_, String>(0))? {
            match folder(db, now, a, &key?) {
                Ok(dir) => page.folders.push(dir),
                Err(e) if e.status == Error::NOT_FOUND.status => continue,
                Err(e) => return Err(e),
            }
        }
    }
    Ok(json!(page))
}

pub(super) fn notify(
    db: &Connection,
    now: i64,
    a: &Actor,
    key: &str,
    upload: i64,
    action: &str,
) -> Result<()> {
    let channel: u32 = db
        .prepare_cached("SELECT channel FROM channels WHERE instance=? AND server=1")?
        .query_row([key], |r| r.get(0))?;
    events::record(
        db,
        now,
        Some(a.id),
        action,
        upload,
        None,
        json!({"channel":channel}),
    )?;
    db.execute(
        "UPDATE outbox SET channel_instance=? WHERE cursor=last_insert_rowid()",
        [key],
    )?;
    Ok(())
}

pub(crate) fn remove(db: &Connection, now: i64, a: &Actor, id: i64) -> Result<Value> {
    let (key, upload, owner): (String, i64, i64) = db.query_row(
        "SELECT f.instance,u.id,u.owner FROM channel_files f
        JOIN upload_intents u ON u.id=f.upload_id WHERE f.id=? AND u.state='confirmed'",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let dir = access(db, now, a, &key)?;
    if !(a.permissions.contains(P::MEDIA_MANAGE) || (a.id == owner && dir.can_upload)) {
        return Err(Error::FORBIDDEN);
    }
    db.execute("DELETE FROM channel_files WHERE id=?", [id])?;
    db.execute(
        "UPDATE upload_intents SET state='removed',cleanup_after=?1 WHERE id=?2
        AND NOT EXISTS(SELECT 1 FROM channel_files WHERE upload_id=?2)",
        params![now, upload],
    )?;
    notify(db, now, a, &key, upload, "file.removed")?;
    Ok(json!({"id":id}))
}

pub(crate) fn cancel(db: &Connection, now: i64, a: &Actor, id: i64) -> Result<Value> {
    if db.execute(
        "UPDATE upload_intents SET state='expired' WHERE id=? AND owner=? AND state='pending'
        AND json_extract(request,'$.purpose')='file'",
        params![id, a.id],
    )? == 0
    {
        return Err(Error::NOT_FOUND);
    }
    events::record(
        db,
        now,
        Some(a.id),
        "file.cancelled",
        id,
        Some(a.id),
        json!({}),
    )?;
    Ok(json!({"id":id}))
}

pub(crate) fn download(
    db: &Connection,
    now: i64,
    a: &Actor,
    id: i64,
    q: Part,
    storage: Option<&Storage>,
) -> Result<Value> {
    let (key, upload): (String, i64) = db.query_row(
        "SELECT instance,upload_id FROM channel_files WHERE id=?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    access(db, now, a, &key)?;
    let storage = storage.ok_or(OFF)?;
    let media = super::media(db, upload, &storage.public_base)?;
    let object = media.objects.first().ok_or(Error::NOT_FOUND)?;
    Ok(json!(sign(storage, object, q.offset)?))
}

pub(super) fn sign(
    storage: &Storage,
    object: &rble_protocol::media::Object,
    offset: u64,
) -> Result<Download> {
    let bytes = object.metadata.bytes;
    if offset >= bytes || !offset.is_multiple_of(DOWNLOAD_CHUNK) {
        return Err(Error::bad("invalid_range"));
    }
    let end = bytes.min(offset.saturating_add(DOWNLOAD_CHUNK)) - 1;
    let range = format!("bytes={offset}-{end}");
    let url = storage.download(&object.key, &range)?;
    Ok(Download {
        url,
        range,
        bytes,
        sha256: object.metadata.sha256.clone(),
    })
}
