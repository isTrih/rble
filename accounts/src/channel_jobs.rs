//! The identity service never writes to the native voice SQLite file.
use crate::{
    Error, Result, events,
    policy::{self, Actor, Permissions as P},
    security::valid_text,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Create {
    name: String,
    #[serde(default)]
    forum: bool,
}
pub fn create(db: &Connection, now: i64, a: &Actor, input: Create) -> Result<Value> {
    a.require(P::CHANNELS_MANAGE)?;
    let name = input.name.trim();
    if name.is_empty() || !valid_text(name, 48) {
        return Err(Error::bad("invalid_channel"));
    }
    if db.prepare("SELECT 1 FROM channels WHERE server=1 AND NOT archived AND native_name=? COLLATE NOCASE")?.exists([name])?
        || db.prepare("SELECT 1 FROM channel_jobs WHERE state='pending' AND action='create' AND name=? COLLATE NOCASE")?.exists([name])?{
        return Err(Error::conflict("channel_exists"))
    }
    if input.forum {
        let key = format!("{:032x}", rand::random::<u128>());
        let number: i64 = db.query_row(
            "SELECT coalesce(max(channel)+1,?) FROM channels WHERE server=1 AND forum",
            [crate::directory::FIRST_FORUM],
            |r| r.get(0),
        )?;
        if number >= i64::from(crate::chat::direct::FIRST_DIRECT) {
            return Err(Error::conflict("channel_limit"));
        }
        db.execute(
            "INSERT INTO channels(instance,server,channel,native_name,forum,native_guard)
          VALUES(?,1,?,?,1,0)",
            params![key, number, name],
        )?;
        return applied(db, now, a, "create", &key, name);
    }
    enqueue(
        db,
        now,
        a,
        "create",
        &format!("{:032x}", rand::random::<u128>()),
        name,
    )
}

pub fn archive(db: &Connection, now: i64, a: &Actor, instance: String) -> Result<Value> {
    a.require(P::CHANNELS_MANAGE)?;
    // Never delete inherited voice rooms or their ACLs through this endpoint.
    if !db.prepare("SELECT 1 FROM channels c WHERE c.instance=?1 AND server=1 AND channel<>0 AND NOT archived
      AND EXISTS(SELECT 1 FROM channel_jobs WHERE instance=?1 AND action='create' AND state='applied')
      AND NOT EXISTS(SELECT 1 FROM channel_layout WHERE default_instance=?1)
      AND NOT EXISTS(SELECT 1 FROM channel_jobs WHERE instance=?1 AND state='pending')
      AND NOT EXISTS(SELECT 1 FROM voice_sessions WHERE instance=?1 AND last_seen>?2)")?
        .exists(params![instance,now-10])?{return Err(Error::conflict("channel_in_use"))}
    if db.execute(
        "UPDATE channels SET archived=1 WHERE instance=? AND forum",
        [&instance],
    )? != 0
    {
        db.execute("DELETE FROM permission_overrides WHERE scope='channel' AND resource=(SELECT channel FROM channels WHERE instance=?)",[&instance])?;
        return applied(db, now, a, "archive", &instance, "");
    }
    enqueue(db, now, a, "archive", &instance, "")
}
// Forum creation has no voice-side job. Record the same auditable applied
// state so native and browser administrators can use one lifecycle.
fn applied(
    db: &Connection,
    now: i64,
    a: &Actor,
    action: &str,
    instance: &str,
    name: &str,
) -> Result<Value> {
    db.execute("INSERT INTO channel_jobs(actor,session_id,instance,action,name,created_at,state) VALUES(?,?,?,?,?,?,'applied')",
        params![a.id,a.session,instance,action,name,now])?;
    let id = db.last_insert_rowid();
    events::record(
        db,
        now,
        Some(a.id),
        "channel.completed",
        id,
        Some(a.id),
        json!({"state":"applied","action":action}),
    )?;
    crate::directory::changed(db, now, Some(a.id))?;
    status(db, a, id)
}
fn enqueue(
    db: &Connection,
    now: i64,
    a: &Actor,
    action: &str,
    instance: &str,
    name: &str,
) -> Result<Value> {
    if db.query_row(
        "SELECT count(*) FROM channel_jobs WHERE state='pending'",
        [],
        |r| r.get::<_, i64>(0),
    )? >= 16
    {
        return Err(Error::BUSY);
    }
    db.execute("INSERT INTO channel_jobs(actor,session_id,instance,action,name,created_at) VALUES(?,?,?,?,?,?)",
        params![a.id,a.session,instance,action,name,now])?;
    let id = db.last_insert_rowid();
    events::record(
        db,
        now,
        Some(a.id),
        "channel.requested",
        id,
        None,
        json!({"action":action}),
    )?;
    status(db, a, id)
}
pub fn status(db: &Connection, a: &Actor, id: i64) -> Result<Value> {
    a.require(P::CHANNELS_MANAGE)?;
    Ok(db.query_row("SELECT state,instance,action FROM channel_jobs WHERE id=?",[id],|r|Ok(json!({
        "id":id,"state":r.get::<_,String>(0)?,"instance":r.get::<_,String>(1)?,"action":r.get::<_,String>(2)?
    })))?)
}

pub fn pending(db: &Connection, now: i64, server: u32) -> Result<Option<Value>> {
    if server != 1 {
        return Ok(None);
    }
    let mut stmt=db.prepare_cached("SELECT j.id,j.actor,j.instance,j.action,j.name,j.created_at,
        EXISTS(SELECT 1 FROM sessions s JOIN accounts a ON s.account=a.id WHERE s.id=j.session_id AND s.account=j.actor
          AND s.expires_at>? AND s.revoked_at IS NULL AND NOT a.disabled AND a.auth_revision=s.revision)
        FROM channel_jobs j WHERE state='pending' AND (dispatched_at IS NULL OR dispatched_at<=?) ORDER BY j.id LIMIT 1")?;
    let mut rows = stmt.query(params![now, now - 4])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let id: i64 = row.get(0)?;
    let actor: i64 = row.get(1)?;
    let instance: String = row.get(2)?;
    let action: String = row.get(3)?;
    let name: String = row.get(4)?;
    let expired = row.get::<_, i64>(5)? <= now - 60;
    let live: bool = row.get(6)?;
    drop(rows);
    let allowed = live
        && policy::resolve(db, actor, String::new(), &[])?
            .permissions
            .contains(P::CHANNELS_MANAGE);
    if expired || !allowed {
        complete(db, now, id, if expired { "expired" } else { "rejected" })?;
        return Ok(None);
    }
    db.execute(
        "UPDATE channel_jobs SET dispatched_at=? WHERE id=?",
        params![now, id],
    )?;
    Ok(Some(
        json!({"id":id,"instance":instance,"action":action,"name":name}),
    ))
}
fn complete(db: &Connection, now: i64, id: i64, state: &str) -> Result<()> {
    let actor: Option<i64> = db
        .query_row(
            "UPDATE channel_jobs SET state=? WHERE id=? AND state='pending' RETURNING actor",
            params![state, id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(actor) = actor {
        events::record(
            db,
            now,
            Some(actor),
            "channel.completed",
            id,
            Some(actor),
            json!({"state":state}),
        )?;
    }
    Ok(())
}
pub fn ack(
    db: &Connection,
    now: i64,
    server: u32,
    id: i64,
    instance: String,
    channel: Option<u32>,
    success: bool,
) -> Result<Value> {
    if server != 1 {
        return Err(Error::FORBIDDEN);
    }
    let job: Option<(String, String)> = db
        .query_row(
            "SELECT action,name FROM channel_jobs
        WHERE id=? AND instance=? AND state='pending' AND dispatched_at IS NOT NULL",
            params![id, instance],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((action, name)) = job {
        if success {
            if action == "create" {
                let id = channel
                    .filter(|id| *id > 0)
                    .ok_or(Error::bad("invalid_channel"))?;
                let native_guard = db
                    .query_row(
                        "SELECT native_guard FROM channels WHERE instance=?",
                        [&instance],
                        |r| r.get(0),
                    )
                    .optional()?
                    .unwrap_or(true);
                crate::directory::sync(
                    db,
                    now,
                    server,
                    vec![crate::directory::NativeChannel {
                        id,
                        instance,
                        name,
                        native_guard,
                    }],
                    false,
                )?;
            } else {
                let id = db.query_row(
                    "SELECT channel FROM channels WHERE instance=? AND server=1 AND channel<>0",
                    [&instance],
                    |r| r.get(0),
                )?;
                crate::directory::sync(
                    db,
                    now,
                    server,
                    vec![crate::directory::NativeChannel {
                        id,
                        instance,
                        name,
                        native_guard: true,
                    }],
                    true,
                )?;
            }
        }
        complete(db, now, id, if success { "applied" } else { "rejected" })?;
    }
    Ok(json!({"ok":true}))
}
