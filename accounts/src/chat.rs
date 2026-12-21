//! Access follows the browsed instance, independently of audio. Native ACL
//! guards still require a recent admission from this device's voice bridge.
use crate::{
    Error, Result, directory, events,
    policy::{Actor, Permissions as P},
};
use rble_protocol::chat::{Access, Channel, Draft, Message, Mode, Quote, Send, Snapshot};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
mod attachments;
pub(crate) mod direct;
pub(crate) mod mentions;
pub mod topics;
pub(crate) use attachments::{can_read_upload, remove_upload};

const PAGE: usize = 32;
const MAX_PINS: usize = 12;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    before: Option<i64>,
    since: Option<i64>,
    instance: Option<String>,
    topic: Option<i64>,
    topics_before: Option<i64>,
}

struct Room {
    channel: Channel,
    revision: i64,
    access: Access,
    peer_read: Option<i64>,
    mass_mentions: bool,
    guarded: bool,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    instance: Option<String>,
    topic: Option<i64>,
}

fn current(
    db: &Connection,
    now: i64,
    actor: &Actor,
    id: u32,
    expected: Option<&str>,
) -> Result<Room> {
    if id >= direct::FIRST_DIRECT {
        return direct::current(db, actor, id, expected);
    }
    let (key,guarded,revision):(String,bool,i64)=db.prepare_cached(
        "SELECT instance,native_guard,revision FROM channels WHERE channel=? AND server=1 AND NOT archived
           ORDER BY rowid DESC LIMIT 1")?.query_row([id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    if expected.is_some_and(|want| want != key) {
        return Err(Error::conflict("channel_changed"));
    }
    let gate = directory::gate(db, now, actor, id, &key, guarded)?;
    if !gate.browse {
        return Err(Error::conflict("voice_required"));
    }
    let p = gate.permissions;
    if !p.contains(P::CHANNEL_VIEW) {
        return Err(Error::FORBIDDEN);
    }
    let channel = directory::channel(db, &key)?;
    let text = channel.profile.mode != Mode::VoiceOnly;
    let send = text && gate.text && p.contains(P::MESSAGES_SEND);
    let access = Access {
        send,
        create_topic: send && p.contains(P::THREADS_CREATE),
        upload: send && p.contains(P::MEDIA_UPLOAD),
        pin: text && p.contains(P::MESSAGES_PIN),
        moderate: text && p.contains(P::MESSAGES_MODERATE),
        configure: actor.permissions.contains(P::CHANNELS_MANAGE),
    };
    Ok(Room {
        channel,
        revision,
        access,
        peer_read: None,
        mass_mentions: p.contains(P::MENTION_ALL),
        guarded,
    })
}

fn by_key(db: &Connection, now: i64, actor: &Actor, key: &str) -> Result<Room> {
    let id = db
        .prepare_cached(
            "SELECT channel FROM channels WHERE server IN (0,1) AND instance=? AND NOT archived",
        )?
        .query_row([key], |r| r.get::<_, u32>(0))?;
    current(db, now, actor, id, Some(key))
}
pub fn require_upload(db: &Connection, now: i64, actor: &Actor, instance: &str) -> Result<()> {
    if !by_key(db, now, actor, instance)?.access.upload {
        return Err(Error::FORBIDDEN);
    }
    Ok(())
}

/// True for content, false for presence-only, absent for inaccessible rooms.
pub fn subscription(db: &Connection, now: i64, actor: &Actor, key: &str) -> Result<Option<bool>> {
    match by_key(db, now, actor, key) {
        Ok(r) => Ok(Some(r.channel.profile.mode != Mode::VoiceOnly)),
        Err(e) if e.status.is_client_error() => Ok(None),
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
    topic: Option<i64>,
) -> Result<Vec<Message>> {
    let filter = if pins {
        "AND m.pinned_at IS NOT NULL ORDER BY m.pinned_at DESC,m.id DESC"
    } else if since.is_some() {
        "AND m.revision>?4 ORDER BY m.id DESC"
    } else {
        "AND m.id<?4 ORDER BY m.id DESC"
    };
    let limit = if pins { MAX_PINS } else { PAGE + 1 } as i64;
    let sql=format!("SELECT m.id,m.author,a.nickname,m.created_at,m.edited_at,m.content,m.pinned_at IS NOT NULL,
        q.id,qa.nickname,q.summary,a.profile_revision,CASE WHEN m.id=?3 THEN 1 ELSE m.floor END,
        CASE WHEN m.content IS NOT NULL THEN m.platform END FROM messages m JOIN accounts a ON a.id=m.author
        LEFT JOIN messages q ON q.id=m.reply_to AND q.instance=m.instance LEFT JOIN accounts qa ON qa.id=q.author
        WHERE m.instance=?1 AND (m.topic IS ?3 OR m.id=?3) {filter} LIMIT ?2");
    let mut statement = db.prepare_cached(&sql)?;
    let mut rows = if pins {
        statement.query(params![key, limit, topic])?
    } else {
        statement.query(params![
            key,
            limit,
            topic,
            since.or(before).unwrap_or(i64::MAX)
        ])?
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
            floor: row.get(11)?,
            platform: row.get(12)?,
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
    let r = current(db, now, actor, id, q.instance.as_deref())?;
    if (q.topics_before.is_some() && (q.before.is_some() || q.since.is_some() || q.topic.is_some()))
        || (q.before.is_some() && q.since.is_some())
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
        topics: Vec::new(),
        topic: None,
        more_topics: None,
        peer_read: r.peer_read,
        opener: None,
    };
    if r.channel.profile.mode == Mode::VoiceOnly {
        if q.topic.is_some() {
            return Err(Error::NOT_FOUND);
        }
        return Ok(json!(snapshot));
    }
    if r.channel.profile.mode == Mode::Direct {
        if q.topic.is_some() || q.topics_before.is_some() {
            return Err(Error::NOT_FOUND);
        }
    } else if let Some(id) = q.topic {
        let t = topics::get(db, key, id)?;
        snapshot.access.send &= !t.locked && !t.archived;
        snapshot.access.upload &= snapshot.access.send;
        snapshot.topic = Some(t);
    } else {
        (snapshot.topics, snapshot.more_topics) = topics::list(db, key, q.topics_before)?;
    }
    if q.topic.is_some() || matches!(r.channel.profile.mode, Mode::Mixed | Mode::Direct) {
        let mut messages = history(db, now, key, q.before, q.since, false, q.topic)?;
        if q.since.is_some() && messages.len() > PAGE {
            messages = history(db, now, key, None, None, false, q.topic)?;
        } else {
            snapshot.delta = q.since.is_some();
        }
        if messages.len() > PAGE {
            messages.truncate(PAGE);
            snapshot.before = messages.last().map(|m| m.id);
        }
        messages.reverse();
        if let Some(topic) = q.topic
            && !snapshot.delta
            && !messages.iter().any(|m| m.id == topic)
        {
            snapshot.opener = history(
                db,
                now,
                key,
                Some(topic.saturating_add(1)),
                None,
                false,
                Some(topic),
            )?
            .into_iter()
            .find(|m| m.id == topic)
            .map(Box::new);
        }
        snapshot.messages = messages;
        if r.channel.profile.mode != Mode::Direct
            && q.before.is_none()
            && (!snapshot.delta || q.since != Some(r.revision))
        {
            snapshot.pins = history(db, now, key, None, None, true, q.topic)?;
        }
    } else {
        snapshot.access.send = false;
    }
    attachments::image_sizes(db, &mut snapshot)?;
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

fn writable(db: &Connection, now: i64, actor: &Actor, id: u32, target: &Target) -> Result<Room> {
    let r = current(db, now, actor, id, target.instance.as_deref())?;
    match r.channel.profile.mode {
        Mode::VoiceOnly => return Err(Error::conflict("voice_only")),
        Mode::Forum if target.topic.is_none() => return Err(Error::conflict("topic_required")),
        _ => {}
    }
    if let Some(topic) = target.topic {
        let t = topics::get(db, &r.channel.instance, topic)?;
        if t.locked || t.archived {
            return Err(Error::conflict("topic_locked"));
        }
    }
    Ok(r)
}

/// Do not expose any draft to a plugin before the member and room are checked.
pub(crate) fn review_instance(
    db: &Connection,
    t: i64,
    a: &Actor,
    id: u32,
    target: &Target,
    topic: bool,
) -> Result<Option<String>> {
    if id >= direct::FIRST_DIRECT {
        return Ok(None);
    }
    let room = current(db, t, a, id, target.instance.as_deref())?;
    if !room.access.send || (topic && !room.access.create_topic) {
        return Err(Error::FORBIDDEN);
    }
    Ok((!room.guarded).then_some(room.channel.instance))
}

pub fn post(
    db: &Connection,
    now: i64,
    actor: &Actor,
    id: u32,
    target: Target,
    input: Send,
) -> Result<Value> {
    let r = writable(db, now, actor, id, &target)?;
    insert(db, now, actor, &r, target.topic, input, None)
}

/// Extension traffic uses the member history, revision, idempotency, quote,
/// forum and pin paths. This is the only entry allowed to attach a card.
pub(crate) fn announce(
    db: &Connection,
    now: i64,
    author: i64,
    post: crate::extensions::Post,
) -> Result<Value> {
    let actor = crate::policy::resolve(db, author, String::new(), &[])?;
    let target = Target {
        instance: Some(post.instance),
        topic: post.topic,
    };
    let room = writable(db, now, &actor, post.channel, &target)?;
    if room.guarded || room.channel.profile.mode == Mode::Direct {
        return Err(Error::FORBIDDEN);
    }
    let mut input = post.message;
    if !input.body.attachments.as_ref().is_none_or(Vec::is_empty) || input.body.text.contains("@{")
    {
        return Err(Error::bad("unsupported_bot_message"));
    }
    let mut card = input.body.card.take();
    if let Some(card) = &mut card {
        if card.title.trim().is_empty()
            || !crate::security::valid_text(&card.title, 96)
            || !crate::rich::emoji(&card.icon)
            || card.fields.len() > 8
            || card.fields.iter().any(|v| {
                v.label.trim().is_empty()
                    || !crate::security::valid_text(&v.label, 48)
                    || v.value.trim().is_empty()
                    || !crate::rich::multiline(&v.value, 256)
            })
        {
            return Err(Error::bad("invalid_card"));
        }
        card.url = card.url.as_deref().map(crate::rich::address).transpose()?;
        if input.body.text.trim().is_empty() {
            input.body.text = "[通知]".into();
        }
    }
    insert(db, now, &actor, &room, post.topic, input, card)
}

fn insert(
    db: &Connection,
    now: i64,
    actor: &Actor,
    r: &Room,
    topic: Option<i64>,
    input: Send,
    card: Option<rble_protocol::chat::Card>,
) -> Result<Value> {
    if !r.access.send {
        return Err(Error::FORBIDDEN);
    }
    if input.body.card.is_some() {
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
    if let Some((id, existing)) = db
        .query_row(
            "SELECT id,topic FROM messages WHERE instance=? AND author=? AND nonce=?",
            params![key, actor.id, input.nonce],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?)),
        )
        .optional()?
    {
        if existing != topic {
            return Err(Error::conflict("nonce_conflict"));
        }
        return Ok(json!({"id":id}));
    }
    if !actor.unmetered
        && db.query_row(
            "SELECT count(*) FROM messages WHERE author=? AND created_at>?",
            params![actor.id, now - 60],
            |row| row.get::<_, i64>(0),
        )? >= 60
    {
        return Err(Error::RATE);
    }
    if let Some(parent) = input.reply_to
        && !db
            .prepare("SELECT 1 FROM messages WHERE instance=?1 AND id=?2 AND content IS NOT NULL AND (topic IS ?3 OR id=?3)")?
            .exists(params![key, parent,topic])?
    {
        return Err(Error::NOT_FOUND);
    }
    let parts = input.body.attachments.clone().unwrap_or_default();
    let (content, summary, targets) = mentions::normalize(db, now, r, input.body, card)?;
    let revision = next(db, key)?;
    db.execute(
        "INSERT INTO messages(instance,author,nonce,created_at,content,summary,reply_to,revision,topic,floor,platform)
        VALUES(?,?,?,?,?,?,?,?,?,CASE WHEN ?9 IS NOT NULL THEN
          (SELECT coalesce(max(floor),1)+1 FROM messages WHERE topic=?9) END,
          (SELECT platform FROM session_platforms WHERE id=?10 AND account=?2))",
        params![
            key,
            actor.id,
            input.nonce,
            now,
            content,
            summary,
            input.reply_to,
            revision,topic,actor.session
        ],
    )?;
    let event = if input.reply_to.is_some() {
        "message.replied"
    } else {
        "message.sent"
    };
    let message = db.last_insert_rowid();
    attachments::link(db, now, r, actor, message, &parts, false)?;
    mentions::index(db, now, r, message, topic, actor.id, targets)?;
    if let Some(parent) = topic {
        db.execute(
            "UPDATE topics SET last_message=? WHERE id=?",
            params![message, parent],
        )?;
    }
    notify(db, now, actor, r, message, event)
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
    target: Target,
    action: Action,
) -> Result<Value> {
    let (channel, id) = path;
    let r = current(db, now, actor, channel, target.instance.as_deref())?;
    if r.channel.profile.mode == Mode::VoiceOnly {
        return Err(Error::conflict("voice_only"));
    }
    let key = &r.channel.instance;
    let (author, pinned, parent,card): (i64, bool, Option<i64>,bool) = db.query_row(
        "SELECT author,pinned_at IS NOT NULL,topic,json_extract(content,'$.card') IS NOT NULL FROM messages
        WHERE instance=? AND id=? AND content IS NOT NULL",
        params![key, id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?,row.get(3)?)),
    )?;
    if let Some(topic) = parent {
        // A hidden thread must no longer provide a way to edit a reply,
        // recreate its media links or consume public pin slots.
        if target.topic.is_some_and(|value| value != topic) {
            return Err(Error::NOT_FOUND);
        }
        topics::get(db, key, topic)?;
    } else if let Some(topic) = target.topic {
        if topic != id {
            return Err(Error::NOT_FOUND);
        }
        topics::get(db, key, topic)?;
    }
    if matches!(action, Action::Edit(_)) {
        let locked = db
            .prepare("SELECT 1 FROM topics WHERE id=coalesce(?,?) AND (locked OR archived)")?
            .exists(params![parent, id])?;
        if locked {
            return Err(Error::conflict("topic_locked"));
        }
    }
    let quotes = !matches!(action, Action::Pin(_));
    let event = match action {
        Action::Pin(enabled) => {
            if !r.access.pin || parent.is_some() || r.channel.profile.mode == Mode::Forum {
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
            if actor.id != author || !r.access.send || card {
                return Err(Error::FORBIDDEN);
            }
            let replacements = body.attachments.clone();
            if replacements.is_none() {
                body.attachments = Some(attachments::existing(db, id)?);
            }
            let (content, summary, targets) = mentions::normalize(db, now, &r, body, None)?;
            mentions::index(db, now, &r, id, parent, actor.id, targets)?;
            if let Some(parts) = replacements {
                attachments::link(db, now, &r, actor, id, &parts, true)?;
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
            db.execute("DELETE FROM message_mentions WHERE message=?1 OR message IN (SELECT id FROM messages WHERE topic=?1)",[id])?;
            if let Some(topic) = parent {
                db.execute("UPDATE topics SET last_message=coalesce((SELECT max(id) FROM messages WHERE topic=?1 AND id<>?2 AND content IS NOT NULL),id) WHERE id=?1 AND last_message=?2",params![topic,id])?;
            } else {
                // Deleting a topic hides its replies and removes attachment grants.
                db.execute("DELETE FROM message_uploads WHERE message_id IN (SELECT id FROM messages WHERE topic=?)",[id])?;
                db.execute(
                    "UPDATE topics SET archived=1,pinned=0,title='',tags='[]' WHERE id=?",
                    [id],
                )?;
            }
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
