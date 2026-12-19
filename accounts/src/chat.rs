//! A message belongs to the actual channel instance of one active voice
//! session. All reads and writes revalidate membership and policy in SQLite.
use crate::{
    Error, Result, directory, events,
    policy::{self, Actor, Permissions as P},
    rich,
};
use rble_protocol::chat::{Access, Channel, Draft, Message, Mode, Quote, Send, Snapshot};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
mod attachments;
pub(crate) use attachments::{can_read_upload, remove_upload};

const PAGE: usize = 32;
const MAX_PINS: usize = 12;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    before: Option<i64>,
    since: Option<i64>,
}

struct Room {
    channel: Channel,
    revision: i64,
    access: Access,
}

/// A member's other logged-in devices are not present in this channel.
fn current(db: &Connection, now: i64, actor: &Actor, expected: Option<u32>) -> Result<Room> {
    let (key,can_text,revision):(String,bool,i64)=db.query_row(
        "SELECT c.instance,v.can_text,c.revision FROM voice_sessions v JOIN channels c ON c.instance=v.instance
         WHERE v.parent_session=? AND v.account=? AND v.server=1 AND c.server=v.server
         AND v.joined_at IS NOT NULL AND v.last_seen>? AND NOT c.archived",
        params![actor.session,actor.id,now-5],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))
        .optional()?.ok_or(Error::conflict("voice_required"))?;
    let channel = directory::channel(db, &key)?;
    if expected.is_some_and(|id| id != channel.id) {
        return Err(Error::conflict("channel_changed"));
    }
    let member = policy::resolve(
        db,
        actor.id,
        String::new(),
        &[("server", 1), ("channel", channel.id.into())],
    )?;
    member.require(P::VOICE_CONNECT | P::CHANNEL_VIEW)?;
    let mixed = channel.profile.mode == Mode::Mixed;
    let send = mixed && can_text && member.permissions.contains(P::MESSAGES_SEND);
    let access = Access {
        send,
        upload: send && member.permissions.contains(P::MEDIA_UPLOAD),
        pin: mixed && member.permissions.contains(P::MESSAGES_PIN),
        moderate: mixed && member.permissions.contains(P::MESSAGES_MODERATE),
        configure: actor.permissions.contains(P::CHANNELS_MANAGE),
    };
    Ok(Room {
        channel,
        revision,
        access,
    })
}

pub fn require_upload(db: &Connection, now: i64, actor: &Actor, instance: &str) -> Result<()> {
    let room = current(db, now, actor, None)?;
    if room.channel.instance != instance {
        return Err(Error::conflict("channel_changed"));
    }
    if !room.access.upload {
        return Err(Error::FORBIDDEN);
    }
    Ok(())
}

/// WebSockets carry only invalidations. Never place chat content in outbox.
pub fn subscription(db: &Connection, now: i64, actor: &Actor) -> Result<(Option<String>, bool)> {
    match current(db, now, actor, None) {
        Ok(r) => Ok((
            Some(r.channel.instance),
            r.channel.profile.mode == Mode::Mixed,
        )),
        Err(e) if e.status.is_client_error() => Ok((None, false)),
        Err(e) => Err(e),
    }
}

fn history(
    db: &Connection,
    now: i64,
    key: &str,
    before: Option<i64>,
    since: Option<i64>,
    pins: bool,
) -> Result<Vec<Message>> {
    let filter = if pins {
        "AND m.pinned_at IS NOT NULL ORDER BY m.pinned_at DESC,m.id DESC"
    } else if since.is_some() {
        "AND m.revision>?3 ORDER BY m.id DESC"
    } else {
        "AND m.id<?3 ORDER BY m.id DESC"
    };
    let limit = if pins { MAX_PINS } else { PAGE + 1 } as i64;
    let sql=format!("SELECT m.id,m.author,a.nickname,m.created_at,m.edited_at,m.content,m.pinned_at IS NOT NULL,
        q.id,qa.nickname,q.summary,a.profile_revision FROM messages m JOIN accounts a ON a.id=m.author
        LEFT JOIN messages q ON q.id=m.reply_to AND q.instance=m.instance LEFT JOIN accounts qa ON qa.id=q.author
        WHERE m.instance=?1 {filter} LIMIT ?2");
    let mut statement = db.prepare_cached(&sql)?;
    let mut rows = if pins {
        statement.query(params![key, limit])?
    } else {
        statement.query(params![key, limit, since.or(before).unwrap_or(i64::MAX)])?
    };
    let mut result = Vec::new();
    let mut cache = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let author: i64 = row.get(1)?;
        let (gear, avatar) = match cache.entry(author) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => {
                let gear = crate::cosmetics::public_equipment(db, author, now)?;
                let avatar = crate::media::avatar_id(
                    db,
                    author,
                    gear.get("avatar")
                        .and_then(|v| v.first())
                        .map(|a| a.asset_id),
                )?;
                e.insert((gear, avatar))
            }
        };
        let quote = if let Some(id) = row.get(7)? {
            Some(Quote {
                id,
                nickname: row.get(8)?,
                summary: row.get(9)?,
            })
        } else {
            None
        };
        let raw: Option<String> = row.get(5)?;
        result.push(Message {
            id: row.get(0)?,
            author,
            profile_revision: row.get(10)?,
            nickname: row.get(2)?,
            created_at: row.get(3)?,
            edited_at: row.get(4)?,
            content: raw.as_deref().map(serde_json::from_str).transpose()?,
            pinned: row.get(6)?,
            equipment: gear.clone(),
            avatar_asset_id: *avatar,
            quote,
        });
    }
    Ok(result)
}

pub fn read(db: &Connection, now: i64, actor: &Actor, id: u32, q: Query) -> Result<Value> {
    let r = current(db, now, actor, Some(id))?;
    if (q.before.is_some() && q.since.is_some())
        || q.before.is_some_and(|v| v <= 0)
        || q.since.is_some_and(|v| v < 0 || v > r.revision)
    {
        return Err(Error::bad("invalid_cursor"));
    }
    let key = &r.channel.instance;
    let mut snapshot = Snapshot {
        channel: r.channel.clone(),
        access: r.access,
        revision: r.revision,
        messages: Vec::new(),
        pins: Vec::new(),
        before: None,
        delta: false,
    };
    if r.channel.profile.mode == Mode::Mixed {
        let mut messages = history(db, now, key, q.before, q.since, false)?;
        if q.since.is_some() && messages.len() > PAGE {
            messages = history(db, now, key, None, None, false)?;
        } else {
            snapshot.delta = q.since.is_some();
        }
        if messages.len() > PAGE {
            messages.truncate(PAGE);
            snapshot.before = messages.last().map(|m| m.id);
        }
        messages.reverse();
        snapshot.messages = messages;
        if q.before.is_none() && (!snapshot.delta || q.since != Some(r.revision)) {
            snapshot.pins = history(db, now, key, None, None, true)?;
        }
    }
    Ok(json!(snapshot))
}

fn next(db: &Connection, key: &str) -> Result<i64> {
    Ok(db.query_row(
        "UPDATE channels SET revision=revision+1 WHERE instance=? RETURNING revision",
        [key],
        |r| r.get(0),
    )?)
}
fn notify(
    db: &Connection,
    now: i64,
    actor: &Actor,
    room: &Room,
    message: i64,
    kind: &str,
) -> Result<Value> {
    events::record(
        db,
        now,
        Some(actor.id),
        kind,
        message,
        None,
        json!({"channel":room.channel.id}),
    )?;
    db.execute(
        "UPDATE outbox SET channel_instance=? WHERE cursor=last_insert_rowid()",
        [&room.channel.instance],
    )?;
    Ok(json!({"id":message}))
}

fn mixed(db: &Connection, now: i64, actor: &Actor, channel: u32) -> Result<Room> {
    let room = current(db, now, actor, Some(channel))?;
    if room.channel.profile.mode == Mode::VoiceOnly {
        return Err(Error::conflict("voice_only"));
    }
    Ok(room)
}
pub fn post(db: &Connection, now: i64, actor: &Actor, id: u32, input: Send) -> Result<Value> {
    let r = mixed(db, now, actor, id)?;
    if !r.access.send {
        return Err(Error::FORBIDDEN);
    }
    if !(16..=64).contains(&input.nonce.len())
        || !input
            .nonce
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err(Error::bad("invalid_nonce"));
    }
    let key = &r.channel.instance;
    if let Some(id) = db
        .query_row(
            "SELECT id FROM messages WHERE instance=? AND author=? AND nonce=?",
            params![key, actor.id, input.nonce],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
    {
        return Ok(json!({"id":id}));
    }
    if db.query_row(
        "SELECT count(*) FROM messages WHERE author=? AND created_at>?",
        params![actor.id, now - 60],
        |row| row.get::<_, i64>(0),
    )? >= 60
    {
        return Err(Error::RATE);
    }
    if let Some(parent) = input.reply_to
        && !db
            .prepare("SELECT 1 FROM messages WHERE instance=? AND id=? AND content IS NOT NULL")?
            .exists(params![key, parent])?
    {
        return Err(Error::NOT_FOUND);
    }
    let parts = input.body.attachments.clone().unwrap_or_default();
    let (content, summary) = rich::normalize(input.body)?;
    let revision = next(db, key)?;
    db.execute(
        "INSERT INTO messages(instance,author,nonce,created_at,content,summary,reply_to,revision)
        VALUES(?,?,?,?,?,?,?,?)",
        params![
            key,
            actor.id,
            input.nonce,
            now,
            content,
            summary,
            input.reply_to,
            revision
        ],
    )?;
    let event = if input.reply_to.is_some() {
        "message.replied"
    } else {
        "message.sent"
    };
    let message = db.last_insert_rowid();
    attachments::link(db, &r, actor.id, message, &parts)?;
    notify(db, now, actor, &r, message, event)
}

pub enum Action {
    Edit(Draft),
    Withdraw,
    Pin(bool),
}
pub fn update(
    db: &Connection,
    now: i64,
    actor: &Actor,
    path: (u32, i64),
    action: Action,
) -> Result<Value> {
    let (channel, id) = path;
    let r = mixed(db, now, actor, channel)?;
    let key = &r.channel.instance;
    let (author, pinned): (i64, bool) = db.query_row(
        "SELECT author,pinned_at IS NOT NULL FROM messages
        WHERE instance=? AND id=? AND content IS NOT NULL",
        params![key, id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let quotes = !matches!(action, Action::Pin(_));
    let event = match action {
        Action::Pin(enabled) => {
            if !r.access.pin {
                return Err(Error::FORBIDDEN);
            }
            if enabled == pinned {
                return Ok(json!({"id":id}));
            }
            if enabled
                && db.query_row(
                    "SELECT count(*) FROM messages WHERE instance=? AND pinned_at IS NOT NULL",
                    [key],
                    |row| row.get::<_, i64>(0),
                )? >= MAX_PINS as i64
            {
                return Err(Error::conflict("pin_limit"));
            }
            db.execute(
                "UPDATE messages SET pinned_at=?,pinned_by=?,revision=? WHERE id=?",
                params![
                    enabled.then_some(now),
                    enabled.then_some(actor.id),
                    next(db, key)?,
                    id
                ],
            )?;
            if enabled {
                "message.pinned"
            } else {
                "message.unpinned"
            }
        }
        Action::Edit(mut body) => {
            if actor.id != author || !r.access.send {
                return Err(Error::FORBIDDEN);
            }
            let replacements = body.attachments.clone();
            if replacements.is_none() {
                body.attachments = Some(attachments::existing(db, id)?);
            }
            let (content, summary) = rich::normalize(body)?;
            if let Some(parts) = replacements {
                db.execute("DELETE FROM message_uploads WHERE message_id=?", [id])?;
                attachments::link(db, &r, author, id, &parts)?;
            }
            db.execute(
                "UPDATE messages SET content=?,summary=?,edited_at=?,revision=? WHERE id=?",
                params![content, summary, now, next(db, key)?, id],
            )?;
            "message.edited"
        }
        Action::Withdraw => {
            if actor.id != author && !r.access.moderate {
                return Err(Error::FORBIDDEN);
            }
            db.execute("DELETE FROM message_uploads WHERE message_id=?", [id])?;
            db.execute("UPDATE messages SET content=NULL,summary=NULL,reply_to=NULL,pinned_at=NULL,pinned_by=NULL,revision=? WHERE id=?",
                params![next(db,key)?,id])?;
            "message.withdrawn"
        }
    };
    // References derive their excerpt from the current original. Return all
    // affected quotes in the next delta, including withdrawals of pinned items.
    if quotes {
        db.execute(
            "UPDATE messages SET revision=(SELECT revision FROM channels WHERE instance=?)
            WHERE instance=? AND reply_to=?",
            params![key, key, id],
        )?;
    }
    notify(db, now, actor, &r, id, event)
}
