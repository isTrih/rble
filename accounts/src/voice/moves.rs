//! One-shot moderator moves. Only a fresh native roster can acknowledge a
//! move. No retry after disconnect, restart, channel replacement or timeout.
use super::{RosterEntry, check_connection, route};
use crate::{
    Error, Result, Service, auth, events,
    policy::{self, Actor, Permissions as P},
    security::digest,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

pub(crate) fn init(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TEMP TABLE voice_moves(
       id INTEGER PRIMARY KEY AUTOINCREMENT, actor INTEGER NOT NULL, sid TEXT NOT NULL, account INTEGER NOT NULL,
       connection TEXT NOT NULL, source TEXT NOT NULL, destination TEXT NOT NULL, created INTEGER NOT NULL,
       sent INTEGER, applied INTEGER
    ) STRICT;
    CREATE UNIQUE INDEX pending_move ON voice_moves(connection) WHERE applied IS NULL;")?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Move {
    pub visit: String,
    pub instance: String,
}

fn moderator(db: &Connection, actor: &Actor, user: i64) -> Result<()> {
    actor.require(P::USERS_MANAGE)?;
    actor.manage(db, user)?;
    if db
        .prepare_cached("SELECT 1 FROM user_roles WHERE account=? AND role=2")?
        .exists([user])?
    {
        return Err(Error::FORBIDDEN);
    }
    Ok(())
}

struct Active {
    connection: String,
    source: String,
    name: String,
    visit: String,
}
fn active(db: &Connection, t: i64, actor: &Actor, user: i64) -> Result<Active> {
    moderator(db, actor, user)?;
    let (connection,source,name,channel,since):(String,String,String,u32,i64)=db.prepare_cached(
        "SELECT v.connection,v.instance,coalesce(nullif(c.nickname,''),c.native_name),c.channel,coalesce(v.instance_since,v.joined_at)
         FROM voice_sessions v JOIN channels c ON v.instance=c.instance JOIN accounts a ON a.id=v.account
         LEFT JOIN sessions s ON s.id=v.parent_session
         WHERE v.account=? AND v.server=1 AND c.server=1 AND NOT c.archived AND NOT a.disabled AND v.revision=a.auth_revision
         AND v.joined_at IS NOT NULL AND v.last_seen>? AND (v.parent_session IS NULL OR (s.expires_at>? AND s.revoked_at IS NULL))")?
         .query_row(params![user,t-6,t],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?
         .ok_or(Error::conflict("voice_offline"))?;
    policy::resolve(
        db,
        actor.id,
        String::new(),
        &[("server", 1), ("channel", channel.into())],
    )?
    .require(P::CHANNEL_VIEW)?;
    let visit = digest(format!("{connection}/{source}/{since}"));
    Ok(Active {
        connection,
        source,
        name,
        visit,
    })
}
fn allowed(db: &Connection, actor: &Actor, user: i64, key: &str) -> Result<()> {
    route(db, user, 1, key)?;
    route(db, actor.id, 1, key)
}
pub fn destinations(db: &Connection, t: i64, actor: &Actor, user: i64) -> Result<Value> {
    let call = active(db, t, actor, user)?;
    let mut q = db.prepare(
        "SELECT instance,coalesce(nullif(nickname,''),native_name) FROM channels
        WHERE server=1 AND NOT forum AND NOT archived AND instance<>? ORDER BY channel",
    )?;
    let mut rows = q.query([&call.source])?;
    let mut channels = vec![];
    while let Some(r) = rows.next()? {
        let key: String = r.get(0)?;
        match allowed(db, actor, user, &key) {
            Ok(()) => channels.push(json!({"instance":key,"name":r.get::<_,String>(1)?})),
            Err(e) if e.status.is_client_error() => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(json!({"visit":call.visit,"source":call.source,"name":call.name,"destinations":channels}))
}

fn enqueue(db: &Connection, t: i64, actor: &Actor, user: i64, input: Move) -> Result<i64> {
    let call = active(db, t, actor, user)?;
    check_connection(&input.instance)?;
    if call.visit != input.visit || input.instance == call.source {
        return Err(Error::conflict("voice_changed"));
    }
    allowed(db, actor, user, &input.instance)?;
    db.execute("DELETE FROM voice_moves WHERE created<=?", [t - 30])?;
    if db
        .prepare("SELECT 1 FROM voice_moves WHERE applied IS NULL AND connection=?")?
        .exists([&call.connection])?
    {
        return Err(Error::conflict("move_pending"));
    }
    if db
        .prepare("SELECT 1 FROM voice_moves WHERE applied IS NULL LIMIT 1 OFFSET 32")?
        .exists([])?
    {
        return Err(Error::BUSY);
    }
    db.execute("INSERT INTO voice_moves(actor,sid,account,connection,source,destination,created) VALUES(?,?,?,?,?,?,?)",
        params![actor.id,actor.session,user,call.connection,call.source,input.instance,t])?;
    let id = db.last_insert_rowid();
    events::record(
        db,
        t,
        Some(actor.id),
        "voice.move_requested",
        user,
        None,
        json!({"source":call.source,"destination":input.instance}),
    )?;
    Ok(id)
}
impl Service {
    pub(crate) async fn move_voice(&self, hash: String, user: i64, input: Move) -> Result<Value> {
        let mut events = self.changes.subscribe();
        let id = self
            .write(move |db, t| enqueue(db, t, &auth::authenticate(db, t, &hash)?, user, input))
            .await?;
        // No SQLite lock or native audio thread is held while waiting.
        let result = tokio::time::timeout(Duration::from_secs(6), async {
            while events.changed().await.is_ok() {
                let state = self
                    .read(move |db, _| {
                        Ok(db.query_row(
                            "SELECT applied FROM voice_moves WHERE id=?",
                            [id],
                            |r| r.get::<_, Option<bool>>(0),
                        )?)
                    })
                    .await?;
                if let Some(ok) = state {
                    return Ok(ok);
                }
            }
            Err(Error::BUSY)
        })
        .await;
        match result {
            Ok(Ok(true)) => Ok(json!({"ok":true})),
            Ok(Ok(false)) => Err(Error::conflict("move_rejected")),
            Ok(Err(e)) => Err(e),
            Err(_) => {
                self.write(move |db, t| complete(db, t, id, false)).await?;
                Err(Error::conflict("move_timeout"))
            }
        }
    }
}
fn complete(db: &Connection, t: i64, id: i64, ok: bool) -> Result<()> {
    let row=db.query_row("UPDATE voice_moves SET applied=? WHERE id=? AND applied IS NULL RETURNING actor,account,source,destination",
        params![ok,id],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?))).optional()?;
    if let Some((actor, user, from, to)) = row {
        events::record(
            db,
            t,
            Some(actor),
            if ok {
                "voice.moved"
            } else {
                "voice.move_rejected"
            },
            user,
            None,
            json!({"source":from,"destination":to}),
        )?;
    }
    Ok(())
}

// An empty queue costs one indexed check per heartbeat batch, not per member.
// An old response cannot override a newer roster revision or a manual move.
pub(super) fn dispatch(
    db: &Connection,
    t: i64,
    server: u32,
    entries: &[RosterEntry],
) -> Result<Value> {
    let mut commands = serde_json::Map::new();
    if server != 1 {
        return Ok(Value::Object(commands));
    }
    let mut q=db.prepare_cached("SELECT m.id,m.actor,m.account,m.connection,m.source,m.destination,m.created,m.sent,
        v.sequence,s.id
        FROM voice_moves m LEFT JOIN voice_sessions v ON v.server=1 AND v.connection=m.connection AND v.account=m.account
        LEFT JOIN sessions s ON s.id=m.sid AND s.account=m.actor AND s.revoked_at IS NULL AND s.expires_at>?1
          AND EXISTS(SELECT 1 FROM accounts a WHERE a.id=s.account AND NOT a.disabled AND a.auth_revision=s.revision)
        WHERE m.applied IS NULL")?;
    let mut rows = q.query([t])?;
    let mut completed = Vec::new();
    let mut sent = Vec::new();
    while let Some(r) = rows.next()? {
        let id: i64 = r.get(0)?;
        let key: String = r.get(3)?;
        let prev: Option<i64> = r.get(7)?;
        let stamp: i64 = r.get(6)?;
        let sequence: Option<i64> = r.get(8)?;
        if stamp <= t - 6 || sequence.is_none() {
            completed.push((id, false));
            continue;
        }
        let Some(p) = entries.iter().find_map(|e| match e {
            RosterEntry::Current(p) if p.connection == key && Some(p.sequence) == sequence => {
                Some(p)
            }
            _ => None,
        }) else {
            continue;
        };
        let destination: String = r.get(5)?;
        if let Some(s) = prev {
            if p.sequence > s {
                completed.push((id, p.instance == destination));
            }
            continue;
        }
        let source: String = r.get(4)?;
        let user: i64 = r.get(2)?;
        let Some(session) = r.get::<_, Option<String>>(9)? else {
            completed.push((id, false));
            continue;
        };
        let permit = policy::resolve(db, r.get(1)?, session, &[]).and_then(|actor| {
            let call = active(db, t, &actor, user)?;
            if call.connection != key || call.source != source {
                return Err(Error::conflict("voice_changed"));
            }
            allowed(db, &actor, user, &destination)
        });
        if stamp <= t - 4 || p.instance != source || permit.is_err() {
            completed.push((id, false));
            continue;
        }
        sent.push((id, p.sequence));
        commands.insert(key, json!({"source":source,"instance":destination}));
    }
    drop(rows);
    for (id, ok) in completed {
        complete(db, t, id, ok)?;
    }
    for (id, sequence) in sent {
        db.execute(
            "UPDATE voice_moves SET sent=? WHERE id=?",
            params![sequence, id],
        )?;
    }
    Ok(Value::Object(commands))
}
