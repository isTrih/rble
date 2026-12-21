//! Private Unix socket bridge. The voice process never opens the identity database.
use crate::{
    Error, Result, Service, events,
    policy::{self, Actor, Permissions as P},
    security::{digest, random_key, valid_key},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    os::unix::fs::{FileTypeExt, PermissionsExt},
    path::Path,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::Semaphore,
    time::timeout,
};

pub(crate) mod moves;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TicketInput {
    server: Option<u32>,
    instance: Option<String>,
    #[serde(default)]
    takeover: bool,
}

fn route(db: &Connection, account: i64, server: u32, instance: &str) -> Result<()> {
    check_connection(instance)?;
    let channel: u32 = db.prepare_cached(
        "SELECT channel FROM channels WHERE server=? AND instance=? AND NOT archived AND NOT forum"
    )?.query_row(params![server,instance], |row| row.get(0))?;
    policy::resolve(
        db,
        account,
        String::new(),
        &[("server", server.into()), ("channel", channel.into())],
    )?
    .require(P::CHANNEL_VIEW | P::VOICE_CONNECT)
}

fn other_connection(
    db: &Connection,
    now: i64,
    account: i64,
    server: u32,
    session: &str,
) -> Result<Option<String>> {
    Ok(db
        .prepare_cached(
            "SELECT connection FROM voice_sessions WHERE account=? AND server=?
        AND parent_session IS NOT ? AND instance IS NOT NULL AND last_seen>?",
        )?
        .query_row(params![account, server, session, now - 10], |r| r.get(0))
        .optional()?)
}

pub fn ticket(db: &Connection, now: i64, actor: &Actor, input: TicketInput) -> Result<Value> {
    let server = input.server.unwrap_or(1);
    if server == 0 {
        return Err(Error::bad("invalid_server"));
    }
    policy::resolve(db, actor.id, String::new(), &[("server", server.into())])?
        .require(P::VOICE_CONNECT)?;
    let previous = if let Some(instance) = &input.instance {
        route(db, actor.id, server, instance)?;
        let previous = other_connection(db, now, actor.id, server, &actor.session)?;
        if previous.is_some() && !input.takeover {
            return Err(Error::conflict("voice_in_use"));
        }
        previous
    } else {
        if input.takeover {
            return Err(Error::bad("missing_voice_destination"));
        }
        None
    };
    let ticket = random_key();
    let hash = digest(&ticket);
    db.execute(
        "DELETE FROM voice_tickets WHERE expires_at<=? OR (session_id=? AND server=?)",
        params![now, actor.session, server],
    )?;
    db.execute(
        "INSERT INTO voice_tickets VALUES(?,?,?,?)",
        params![hash, actor.session, server, now + 30],
    )?;
    if let Some(instance) = input.instance {
        db.execute(
            "INSERT INTO voice_ticket_routes VALUES(?,?,?)",
            params![hash, instance, previous],
        )?;
    }
    Ok(json!({"ticket":format!("rble-v1:{ticket}"),"expires_at":now+30,"server":server}))
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Health,
    Authenticate {
        server: u32,
        ip: Option<std::net::IpAddr>,
        username: String,
        password: String,
        connection: String,
    },
    ChannelResult {
        server: u32,
        id: i64,
        instance: String,
        channel: Option<u32>,
        success: bool,
    },
    Catalog {
        server: u32,
        channels: Vec<crate::directory::NativeChannel>,
        removed: bool,
    },
    Refresh {
        server: u32,
        connections: Vec<RosterEntry>,
    },
    Leave {
        server: u32,
        connection: String,
    },
}
#[derive(Deserialize)]
#[serde(untagged)]
enum RosterEntry {
    Current(Presence),
    // During a rolling upgrade the old bridge can renew audio, never chat.
    Legacy(String),
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Presence {
    connection: String,
    sequence: i64,
    channel: u32,
    instance: String,
    text: bool,
    // Missing or malformed optional diagnostics must never invalidate a voice lease.
    quality: Option<Value>,
}

fn check_connection(connection: &str) -> Result<()> {
    if connection.len() != 32 || !connection.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(Error::bad("invalid_connection"));
    }
    Ok(())
}
pub(crate) fn finish_device(db: &Connection, now: i64, sid: &str) -> Result<()> {
    let links = db
        .prepare("SELECT server,connection FROM voice_sessions WHERE parent_session=?")?
        .query_map([sid], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (server, key) in links {
        finish(db, now, server, &key)?;
    }
    Ok(())
}
fn duration(
    db: &Connection,
    now: i64,
    server: u32,
    id: i64,
    instance: Option<&str>,
    seconds: i64,
) -> Result<()> {
    events::record(
        db,
        now,
        Some(id),
        "voice.duration_recorded",
        id,
        None,
        json!({"server":server,"seconds":seconds.max(0),"instance":instance}),
    )
}
fn finish(db: &Connection, now: i64, server: u32, key: &str) -> Result<()> {
    let row:Option<(i64,Option<i64>,i64,Option<String>)>=db.query_row("DELETE FROM voice_sessions WHERE connection=? AND server=? RETURNING account,CASE WHEN instance IS NULL THEN joined_at ELSE instance_since END,last_seen,instance",
        params![key,server],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
    if let Some((id, Some(joined), last, instance)) = row {
        let seconds = (now.min(last + 5) - joined).max(0);
        if server == 1
            && let Some(key) = instance.as_deref()
        {
            crate::directory::presence_changed(db, now, key)?;
        }
        events::record(
            db,
            now,
            Some(id),
            "voice.left",
            id,
            Some(id),
            json!({"server":server,"instance":instance}),
        )?;
        duration(db, now, server, id, instance.as_deref(), seconds)?;
    }
    Ok(())
}
/// The bridge attests the actual native channel after ACL checks. Only the
/// ticket's parent session can use this admission in guarded channels.
fn renew(
    db: &Connection,
    now: i64,
    server: u32,
    key: &str,
    presence: Option<&Presence>,
) -> Result<bool> {
    let mut q = db.prepare_cached(
        "SELECT v.account,v.joined_at IS NULL,v.rowid,v.sequence,v.instance,v.can_text,v.instance_since
        FROM voice_sessions v JOIN accounts a ON a.id=v.account
        LEFT JOIN sessions s ON v.parent_session=s.id WHERE v.connection=? AND v.server=?
        AND NOT a.disabled AND a.auth_revision=v.revision AND v.last_seen>?
        AND (v.parent_session IS NULL OR (s.id IS NOT NULL AND s.expires_at>? AND s.revoked_at IS NULL))")?;
    let mut rows = q.query(params![key, server, now - 10, now])?;
    let Some(row) = rows.next()? else {
        return Ok(false);
    };
    let id: i64 = row.get(0)?;
    let first: bool = row.get(1)?;
    let order: i64 = row.get(2)?;
    let sequence: i64 = row.get(3)?;
    let previous: Option<String> = row.get(4)?;
    let can_text: bool = row.get(5)?;
    let since: Option<i64> = row.get(6)?;
    drop(rows);
    let mut scopes = vec![("server", i64::from(server))];
    if let Some(p) = presence {
        if p.channel >= crate::directory::FIRST_FORUM
            || check_connection(&p.instance).is_err()
            || p.sequence <= 0
        {
            return Ok(false);
        }
        if p.sequence <= sequence {
            return Ok(true);
        }
        scopes.push(("channel", i64::from(p.channel)));
    }
    if !policy::resolve(db, id, String::new(), &scopes)?
        .permissions
        .contains(P::VOICE_CONNECT)
    {
        return Ok(false);
    }
    let channel = presence.map(|p| p.channel);
    if let Some(p) = presence {
        if previous.as_ref() != Some(&p.instance) {
            db.execute("INSERT INTO channels(instance,server,channel) VALUES(?,?,?) ON CONFLICT(instance) DO NOTHING",
                params![p.instance,server,p.channel])?;
            if !db
                .prepare_cached(
                    "SELECT 1 FROM channels WHERE instance=? AND server=? AND channel=? AND NOT forum AND NOT archived",
                )?
                .exists(params![p.instance, server, p.channel])?
            {
                return Ok(false);
            }
            if previous.is_none() {
                // A failed new login must not evict the existing device. Only
                // switch ownership on the first successful native admission.
                let other: Option<(i64, String)> = db
                    .query_row(
                        "SELECT rowid,connection FROM voice_sessions
                    WHERE account=? AND server=? AND instance IS NOT NULL",
                        params![id, server],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                if let Some((other_order, other_key)) = other {
                    if other_order > order {
                        return Ok(false);
                    }
                    finish(db, now, server, &other_key)?;
                }
            }
        }
        if let (Some(old), Some(start)) = (previous.as_deref(), since)
            && old != p.instance
        {
            duration(db, now, server, id, Some(old), now - start)?;
        }
        if !first && (previous.as_ref() != Some(&p.instance) || can_text != p.text) {
            events::record(
                db,
                now,
                Some(id),
                "voice.channel_changed",
                id,
                Some(id),
                json!({"server":server,"channel":channel,"instance":p.instance}),
            )?;
        }
        let quality = p
            .quality
            .as_ref()
            .and_then(|v| rble_protocol::chat::Measurements::deserialize(v).ok())
            .and_then(|m| m.assess())
            .and_then(|q| serde_json::to_string(&q).ok());
        db.execute(
            "UPDATE voice_sessions SET last_seen=?,joined_at=coalesce(joined_at,?1),
           instance_since=CASE WHEN instance IS ?2 THEN coalesce(instance_since,?1) ELSE ?1 END,
           instance=?2,sequence=?3,can_text=?4,link_quality=?5 WHERE connection=?6",
            params![now, p.instance, p.sequence, p.text, quality, key],
        )?;
    } else if previous.is_none() {
        db.execute("UPDATE voice_sessions SET last_seen=?,joined_at=coalesce(joined_at,?) WHERE connection=?",params![now,now,key])?;
    } else {
        return Ok(false);
    }
    if first {
        events::record(
            db,
            now,
            Some(id),
            "voice.joined",
            id,
            Some(id),
            json!({"server":server,"channel":channel,"instance":presence.map(|p|&p.instance)}),
        )?;
    }
    if server == 1
        && let Some(p) = presence
        && (previous.as_ref() != Some(&p.instance) || can_text != p.text)
    {
        if let Some(old) = previous
            && old != p.instance
        {
            crate::directory::presence_changed(db, now, &old)?;
        }
        crate::directory::presence_changed(db, now, &p.instance)?;
    }
    Ok(true)
}

impl Service {
    async fn handle_voice(&self, request: Request) -> Result<Value> {
        match request {
            Request::Health => {
                self.read(|db, _| {
                    events::latest(db)?;
                    Ok(json!({"ok":true}))
                })
                .await
            }
            Request::Authenticate {
                server,
                ip,
                username,
                password,
                connection,
            } => {
                check_connection(&connection)?;
                let access = self.locate(ip, "voice");
                if server == 0 || password.len() > 512 || username.len() > 128 {
                    return Err(Error::LOGIN);
                }
                let (login, ticket) = if let Some(ticket) = password.strip_prefix("rble-v1:") {
                    if !valid_key(ticket) {
                        return Err(Error::LOGIN);
                    }
                    (None, Some(digest(ticket)))
                } else {
                    (
                        Some(self.verify_login(username.clone(), password).await?),
                        None,
                    )
                };
                self.write(move|db,now|{
                    let mut requested = None;
                    let (id,revision,parent)=if let Some(hash)=ticket{
                        let row:Option<(i64,i64,String)>=db.query_row("SELECT s.account,s.revision,s.id FROM voice_tickets t JOIN sessions s ON t.session_id=s.id
                            WHERE t.digest=? AND t.server=? AND t.expires_at>? AND s.expires_at>? AND s.revoked_at IS NULL",
                            params![hash,server,now,now],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
                        let (id,rev,sid)=row.ok_or(Error::LOGIN)?;
                        if let Some((instance, previous)) = db.query_row(
                            "SELECT instance,previous_connection FROM voice_ticket_routes WHERE ticket=?", [&hash],
                            |r| Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?))).optional()? {
                            route(db,id,server,&instance)?;
                            if let Some(active) = other_connection(db,now,id,server,&sid)?
                                && Some(active) != previous {
                                return Err(Error::LOGIN);
                            }
                            requested = Some(instance);
                        }
                        db.execute("DELETE FROM voice_tickets WHERE digest=?",[hash])?;
                        (id,rev,Some(sid))
                    }else{
                        let (id,rev)=login.ok_or(Error::LOGIN)?;
                        (id,rev,None)
                    };
                    let name:String=db.query_row("SELECT username FROM accounts WHERE id=? AND auth_revision=? AND login=? AND NOT disabled",
                        params![id,revision,username.to_ascii_lowercase()],|r|r.get(0)).optional()?.ok_or(Error::LOGIN)?;
                    let actor=policy::resolve(db,id,String::new(),&[("server",server.into())])?;
                    actor.require(P::VOICE_CONNECT)?;
                    let device:Option<String>=db.query_row("SELECT device_id FROM sessions WHERE id=?",[&parent],|r|r.get(0)).optional()?;
                    access.record(db,now,id,device.as_deref())?;
                    // Only a subsequent roster refresh confirms that native ACL checks passed.
                    db.execute("INSERT INTO voice_sessions(connection,server,account,parent_session,revision,joined_at,last_seen) VALUES(?,?,?,?,?,NULL,?)",params![connection,server,id,parent,revision,now])?;
                    let default_channel:Option<String>=db.query_row(
                        "SELECT c.instance FROM channel_layout l JOIN channels c ON c.instance=l.default_instance
                         WHERE c.server=? AND l.server=c.server AND NOT c.archived AND NOT c.forum",[server],|r|r.get(0)).optional()?;
                    let strict = requested.is_some();
                    let muted = db.prepare_cached("SELECT 1 FROM voice_mutes WHERE account=?")?.exists([id])?;
                    Ok(json!({"ok":true,"id":id,"username":name,"revision":revision,"default_channel":requested.or(default_channel),
                        "strict_channel":strict,"voice_muted":muted,
                        "view_ip":actor.permissions.contains(P::IP_HISTORY_VIEW)}))
                }).await
            }
            Request::ChannelResult {
                server,
                id,
                instance,
                channel,
                success,
            } => {
                self.write(move |db, now| {
                    crate::channel_jobs::ack(db, now, server, id, instance, channel, success)
                })
                .await
            }
            Request::Catalog {
                server,
                channels,
                removed,
            } => {
                self.write(move |db, now| {
                    crate::directory::sync(db, now, server, channels, removed)
                })
                .await
            }
            Request::Refresh {
                server,
                connections,
            } => {
                if connections.len() > 512 {
                    return Err(Error::bad("too_many_connections"));
                }
                self.voice_heartbeat
                    .store(crate::db::now(), std::sync::atomic::Ordering::Relaxed);
                self.write(move |db, now| {
                    let mut live = Vec::with_capacity(connections.len());
                    let mut muted = Vec::new();
                    let mut restriction = db.prepare_cached("SELECT 1 FROM voice_mutes m JOIN voice_sessions v ON m.account=v.account WHERE v.connection=?")?;
                    for entry in &connections {
                        let (key, presence) = match entry {
                            RosterEntry::Current(p) => (&p.connection, Some(p)),
                            RosterEntry::Legacy(s) => (s, None),
                        };
                        check_connection(key)?;
                        if renew(db, now, server, key, presence)? {
                            live.push(key.clone());
                            if restriction.exists([key])? {
                                muted.push(key.clone());
                            }
                        } else {
                            finish(db, now, server, key)?;
                        }
                    }
                    let moves=moves::dispatch(db,now,server,&connections)?;
                    Ok(json!({"ok":true,"live":live,"muted":muted,"moves":moves,"job":crate::channel_jobs::pending(db,now,server)?}))
                })
                .await
            }
            Request::Leave { server, connection } => {
                check_connection(&connection)?;
                self.write(move |db, now| {
                    finish(db, now, server, &connection)?;
                    Ok(json!({"ok":true}))
                })
                .await
            }
        }
    }
    pub async fn cleanup(&self) -> Result<()> {
        self.write(|db, now| {
            let stale = db
                .prepare("SELECT server,connection FROM voice_sessions WHERE last_seen<=?")?
                .query_map([now - 10], |r| {
                    Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (server, connection) in stale {
                finish(db, now, server, &connection)?
            }
            db.execute("DELETE FROM voice_tickets WHERE expires_at<=?", [now])?;
            db.execute("DELETE FROM ws_tickets WHERE expires_at<=?", [now])?;
            crate::cosmetics::expire(db, now)?;
            db.execute("DELETE FROM password_resets WHERE expires_at<=?", [now])?;
            db.execute(
                "DELETE FROM connection_history WHERE at<?",
                [now - 90 * 86400],
            )?;
            db.execute(
                "DELETE FROM sessions WHERE coalesce(resume_until,expires_at)<=? OR revoked_at<=?",
                params![now - 86400, now - 86400],
            )?;
            Ok(())
        })
        .await
    }
}
async fn handle(service: Service, mut socket: UnixStream) -> Result<()> {
    let mut body = Vec::new();
    let n = BufReader::new((&mut socket).take(32769))
        .read_until(b'\n', &mut body)
        .await?;
    if n > 32768 || !body.ends_with(b"\n") {
        return Err(Error::bad("invalid_frame"));
    }
    let req = serde_json::from_slice(&body)?;
    let response = service
        .handle_voice(req)
        .await
        .unwrap_or_else(|e| json!({"ok":false,"retry":e.status.is_server_error()}));
    socket.write_all(response.to_string().as_bytes()).await?;
    socket.write_all(b"\n").await?;
    Ok(())
}
pub async fn bind(path: &Path) -> Result<UnixListener> {
    if let Ok(meta) = path.symlink_metadata() {
        if !meta.file_type().is_socket() {
            return Err(Error::STORAGE);
        }
        match UnixStream::connect(path).await {
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                std::fs::remove_file(path)?
            }
            _ => return Err(Error::conflict("socket_in_use")),
        }
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}
pub async fn serve(service: Service, listener: UnixListener) -> Result<()> {
    let slots = Arc::new(Semaphore::new(32));
    loop {
        let (socket, _) = listener.accept().await?;
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let svc = service.clone();
        tokio::spawn(async move {
            let _permit = slot;
            let _ = timeout(Duration::from_secs(4), handle(svc, socket)).await;
        });
    }
}

/// Probe the running process and the registry without starting another writer.
pub async fn check(path: &Path) -> Result<()> {
    let probe = async {
        let mut socket = UnixStream::connect(path).await?;
        socket.write_all(b"{\"op\":\"health\"}\n").await?;
        let mut result = Vec::new();
        socket.take(512).read_to_end(&mut result).await?;
        if serde_json::from_slice::<Value>(&result)?["ok"] != true {
            return Err(Error::STORAGE);
        }
        Ok(())
    };
    timeout(Duration::from_secs(3), probe)
        .await
        .map_err(|_| Error::BUSY)?
}
