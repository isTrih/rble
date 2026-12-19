//! A topic's id is its first message. Forum posts and mixed-channel
//! threads share quoting, uploads, moderation, rate limits and edit history.
use super::{Target, current, insert, next, notify};
use crate::{Error, Result, policy::Actor, security::valid_text};
use rble_protocol::chat::{Mode, NewTopic, Topic, TopicSettings};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

const SELECT: &str = "SELECT t.id,t.title,t.tags,m.summary,m.author,a.nickname,m.created_at,
    l.created_at,t.last_message,(SELECT count(*) FROM messages r WHERE r.instance=t.instance
    AND r.topic=t.id AND r.content IS NOT NULL),t.pinned,t.locked,t.archived
    FROM topics t JOIN messages m ON m.id=t.id JOIN accounts a ON a.id=m.author
    JOIN messages l ON l.id=t.last_message WHERE t.instance=?1 AND m.content IS NOT NULL";

fn parse(r: &rusqlite::Row<'_>) -> rusqlite::Result<Topic> {
    Ok(Topic {
        id: r.get(0)?,
        title: r.get(1)?,
        tags: serde_json::from_str(&r.get::<_, String>(2)?)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        summary: r.get(3)?,
        author: r.get(4)?,
        nickname: r.get(5)?,
        created_at: r.get(6)?,
        last_active: r.get(7)?,
        last_message: r.get(8)?,
        replies: r.get(9)?,
        pinned: r.get(10)?,
        locked: r.get(11)?,
        archived: r.get(12)?,
    })
}
pub(super) fn get(db: &Connection, key: &str, id: i64) -> Result<Topic> {
    Ok(db
        .prepare_cached(&format!("{SELECT} AND t.id=?2"))?
        .query_row(params![key, id], parse)?)
}
pub(super) fn list(
    db: &Connection,
    key: &str,
    before: Option<i64>,
) -> Result<(Vec<Topic>, Option<i64>)> {
    let (pin, last) = if let Some(id) = before {
        let topic = get(db, key, id)?;
        (i64::from(topic.pinned), topic.last_message)
    } else {
        (2, i64::MAX)
    };
    let mut list = db
        .prepare_cached(&format!(
            "{SELECT} AND (t.pinned,t.last_message)<(?2,?3)
        ORDER BY t.pinned DESC,t.last_message DESC LIMIT 33"
        ))?
        .query_map(params![key, pin, last], parse)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let more = if list.len() > 32 {
        list.pop();
        list.last().map(|t| t.id)
    } else {
        None
    };
    Ok((list, more))
}

pub fn create(
    db: &Connection,
    now: i64,
    actor: &Actor,
    channel: u32,
    target: Target,
    mut input: NewTopic,
) -> Result<Value> {
    let r = current(db, now, actor, channel, target.instance.as_deref())?;
    if !r.access.create_topic {
        return Err(Error::FORBIDDEN);
    }
    let key = &r.channel.instance;
    let title = input.title.trim();
    for tag in &mut input.tags {
        *tag = tag.trim().to_owned();
    }
    if title.is_empty()
        || !valid_text(title, 96)
        || input.tags.len() > 6
        || input
            .tags
            .iter()
            .enumerate()
            .any(|(i, t)| t.is_empty() || !valid_text(t, 24) || input.tags[..i].contains(t))
        || target.topic.is_some()
    {
        return Err(Error::bad("invalid_topic"));
    }
    let id = match (r.channel.profile.mode, input.post, input.source) {
        (Mode::Forum, Some(post), None) if post.reply_to.is_none() => {
            let id = insert(db, now, actor, &r, None, post, None)?["id"]
                .as_i64()
                .ok_or(Error::STORAGE)?;
            if db
                .prepare("SELECT 1 FROM topics WHERE id=?")?
                .exists([id])?
            {
                return Ok(json!({"id":id}));
            }
            id
        }
        (Mode::Mixed, None, Some(id)) => {
            if !db.prepare("SELECT 1 FROM messages WHERE id=? AND instance=? AND topic IS NULL AND content IS NOT NULL")?
                .exists(params![id,key])? {return Err(Error::NOT_FOUND)}
            if db
                .prepare("SELECT 1 FROM topics WHERE id=?")?
                .exists([id])?
            {
                return Err(Error::conflict("topic_exists"));
            }
            next(db, key)?;
            id
        }
        _ => return Err(Error::bad("invalid_topic_source")),
    };
    db.execute(
        "INSERT INTO topics(id,instance,title,tags,last_message) VALUES(?1,?2,?3,?4,?1)",
        params![id, key, title, serde_json::to_string(&input.tags)?],
    )?;
    notify(db, now, actor, &r, id, "topic.created")
}

pub fn configure(
    db: &Connection,
    now: i64,
    actor: &Actor,
    path: (u32, i64),
    target: Target,
    i: TopicSettings,
) -> Result<Value> {
    let (channel, id) = path;
    let r = current(db, now, actor, channel, target.instance.as_deref())?;
    if (i.pinned.is_some() && !r.access.pin)
        || ((i.locked.is_some() || i.archived.is_some()) && !r.access.moderate)
    {
        return Err(Error::FORBIDDEN);
    }
    if target.topic.is_some() || (i.pinned.is_none() && i.locked.is_none() && i.archived.is_none())
    {
        return Err(Error::bad("invalid_topic"));
    }
    let key = &r.channel.instance;
    let t = get(db, key, id)?;
    if i.pinned == Some(true)
        && !t.pinned
        && db.query_row(
            "SELECT count(*) FROM topics WHERE instance=? AND pinned",
            [key],
            |r| r.get::<_, i64>(0),
        )? >= super::MAX_PINS as i64
    {
        return Err(Error::conflict("pin_limit"));
    }
    db.execute("UPDATE topics SET pinned=coalesce(?,pinned),locked=coalesce(?,locked),archived=coalesce(?,archived) WHERE id=?",
        params![i.pinned,i.locked,i.archived,id])?;
    next(db, key)?;
    notify(db, now, actor, &r, id, "topic.updated")
}

pub fn read_through(
    db: &Connection,
    now: i64,
    actor: &Actor,
    path: (u32, i64),
    target: Target,
) -> Result<Value> {
    let (channel, id) = path;
    let r = current(db, now, actor, channel, target.instance.as_deref())?;
    let key = &r.channel.instance;
    let topic = target.topic;
    if r.channel.profile.mode == Mode::VoiceOnly
        || !db
            .prepare_cached(
                "SELECT 1 FROM messages WHERE id=?1 AND instance=?2 AND
            (topic IS ?3 OR id=?3)",
            )?
            .exists(params![id, key, topic])?
    {
        return Err(Error::NOT_FOUND);
    }
    let moved = if let Some(topic) = topic {
        get(db, key, topic)?;
        db.execute(
            "INSERT INTO topic_reads(account,instance,topic,message) VALUES(?,?,?,?)
           ON CONFLICT(account,topic) DO UPDATE SET message=excluded.message
           WHERE excluded.message>topic_reads.message",
            params![actor.id, key, topic, id],
        )?
    } else {
        db.execute(
            "INSERT INTO channel_reads(account,instance,message) VALUES(?,?,?)
           ON CONFLICT(account,instance) DO UPDATE SET message=excluded.message
           WHERE excluded.message>channel_reads.message",
            params![actor.id, key, id],
        )?
    };
    if moved > 0 {
        db.execute(
            "DELETE FROM message_mentions WHERE account=?1 AND instance=?2 AND message<=?3
            AND message IN (SELECT id FROM messages WHERE instance=?2 AND (topic IS ?4 OR id=?4))",
            params![actor.id, key, id, topic],
        )?;
        db.execute("INSERT INTO outbox(event_id,type,occurred_at,aggregate_type,aggregate_id,aggregate_revision,request_id,payload,recipient)
            VALUES(?,'channel.read',?,'channel',?,?,?,'{}',?)",
            params![crate::security::random_key(),now,channel,id,crate::security::random_key(),actor.id])?;
        if r.channel.profile.mode == Mode::Direct {
            db.execute("INSERT INTO outbox(event_id,type,occurred_at,aggregate_type,aggregate_id,aggregate_revision,request_id,payload,channel_instance)
                VALUES(?,'direct.read',?,'channel',?,?,?,?,?)",params![crate::security::random_key(),now,channel,id,crate::security::random_key(),json!({"channel":channel}).to_string(),key])?;
        }
    }
    Ok(json!({"ok":true}))
}
