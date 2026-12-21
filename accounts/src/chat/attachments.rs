//! Storage objects are resolved on demand. A channel grant exists only as long
//! as the referencing post is readable in the member's current policy.
use super::{Room, next, subscription};
use crate::{Error, Result, events, policy::Actor};
use rble_protocol::chat::{Attachment, Content, ImageSize, Run, Snapshot};
use rusqlite::{Connection, params};
use serde_json::json;

/// Read one bounded batch for the authorized page, pins and opener. The
/// original messages remain immutable and older uploads work without backfill.
pub(super) fn image_sizes(db: &Connection, page: &mut Snapshot) -> Result<()> {
    let mut bodies = Vec::new();
    let mut uploads = Vec::new();
    for post in page
        .messages
        .iter_mut()
        .chain(&mut page.pins)
        .chain(page.opener.as_deref_mut())
    {
        let Some(body) = post.content.as_mut() else {
            continue;
        };
        body.image_sizes.clear();
        for part in &body.attachments {
            if let Attachment::Image { upload_id } = part {
                uploads.push(*upload_id);
            }
        }
        if !body.attachments.is_empty() {
            bodies.push(body);
        }
    }
    if uploads.is_empty() {
        return Ok(());
    }
    let mut statement = db.prepare_cached(
        "SELECT id, json_extract(request,'$.primary.width'), json_extract(request,'$.primary.height')
         FROM upload_intents WHERE id IN (SELECT value FROM json_each(?1))
         AND state='confirmed' AND json_extract(request,'$.purpose')='image'
         AND json_extract(request,'$.primary.width') BETWEEN 1 AND 8192
         AND json_extract(request,'$.primary.height') BETWEEN 1 AND 8192"
    )?;
    let sizes = statement
        .query_map([serde_json::to_string(&uploads)?], |row| {
            let upload_id = row.get(0)?;
            Ok((
                upload_id,
                ImageSize {
                    upload_id,
                    width: row.get(1)?,
                    height: row.get(2)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<std::collections::BTreeMap<_, _>>>()?;
    for body in bodies {
        body.image_sizes
            .extend(body.attachments.iter().filter_map(|part| match part {
                Attachment::Image { upload_id } => sizes.get(upload_id).copied(),
                _ => None,
            }));
    }
    Ok(())
}

pub(super) fn link(
    db: &Connection,
    now: i64,
    room: &Room,
    actor: &Actor,
    message: i64,
    parts: &[Attachment],
    replace: bool,
) -> Result<()> {
    if !parts.is_empty() && !room.access.upload {
        return Err(Error::FORBIDDEN);
    }
    // Re-check the source and destination in the same write transaction.
    // Resolve all old references before replacing any links during an edit.
    let mut ids = Vec::with_capacity(parts.len());
    for part in parts {
        let Some(id) = part.upload_id() else { continue };
        let kind = if part.is_video() { "video" } else { "image" };
        let (owner, source): (i64, String) = db
            .prepare_cached(
                "SELECT owner,json_extract(request,'$.channel') FROM upload_intents
             WHERE id=? AND state='confirmed' AND json_extract(request,'$.purpose')=?
             AND json_extract(request,'$.channel') IS NOT NULL",
            )?
            .query_row(params![id, kind], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let original = actor.id == owner
            && (room.channel.instance == source
                || subscription(db, now, actor, &source)? == Some(true));
        if !original && !can_read_upload(db, now, actor, id)? {
            return Err(Error::NOT_FOUND);
        }
        ids.push(id);
    }
    if replace {
        db.execute("DELETE FROM message_uploads WHERE message_id=?", [message])?;
    }
    for id in ids {
        db.execute(
            "INSERT INTO message_uploads(message_id,upload_id) VALUES(?,?)",
            params![message, id],
        )?;
    }
    Ok(())
}

pub(super) fn existing(db: &Connection, message: i64) -> Result<Vec<Attachment>> {
    let raw: String = db.query_row("SELECT content FROM messages WHERE id=?", [message], |r| {
        r.get(0)
    })?;
    Ok(serde_json::from_str::<Content>(&raw)?.attachments)
}

pub(crate) fn can_read_upload(
    db: &Connection,
    now: i64,
    actor: &Actor,
    upload: i64,
) -> Result<bool> {
    let mut sources = db.prepare_cached(
        "SELECT DISTINCT m.instance FROM message_uploads u JOIN messages m ON m.id=u.message_id
         WHERE u.upload_id=? AND m.content IS NOT NULL",
    )?;
    for key in sources.query_map([upload], |r| r.get::<_, String>(0))? {
        if subscription(db, now, actor, &key?)? == Some(true) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Strip only the removed object, retaining text, pins and other files. This
/// also updates quote excerpts and invalidates the correct channel instance.
pub(crate) fn remove_upload(db: &Connection, now: i64, actor: &Actor, upload: i64) -> Result<()> {
    // Stream the immutable link index only. Do not mutate the result set
    // being scanned or collect an unbounded list of message bodies.
    let mut posts = db.prepare("SELECT message_id FROM message_uploads WHERE upload_id=?")?;
    let mut read = db.prepare(
        "SELECT m.instance,m.content,c.channel FROM messages m
          JOIN channels c ON c.instance=m.instance WHERE m.id=? AND m.content IS NOT NULL",
    )?;
    let mut previous = String::new();
    let mut revision = 0;
    for message in posts.query_map([upload], |r| r.get::<_, i64>(0))? {
        let message = message?;
        let (key, raw, channel): (String, String, u32) =
            read.query_row([message], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        let mut content: Content = serde_json::from_str(&raw)?;
        if previous != key {
            revision = next(db, &key)?;
            events::record(
                db,
                now,
                Some(actor.id),
                "message.edited",
                message,
                None,
                json!({"channel":channel}),
            )?;
            db.execute(
                "UPDATE outbox SET channel_instance=? WHERE cursor=last_insert_rowid()",
                [&key],
            )?;
            previous.clone_from(&key);
        }
        content
            .attachments
            .retain(|entry| entry.upload_id() != Some(upload));
        if content.runs.iter().all(|run| run.text.trim().is_empty()) && content.card.is_none() {
            let label = match content.attachments.first() {
                Some(item) if item.is_video() => "[视频]",
                Some(_) => "[图片]",
                None => "[附件已撤下]",
            };
            if content.attachments.is_empty() {
                content.text = label.into();
                content.runs = vec![Run {
                    text: label.into(),
                    ..Default::default()
                }];
            }
            db.execute(
                "UPDATE messages SET summary=? WHERE id=?",
                params![label, message],
            )?;
            db.execute(
                "UPDATE messages SET revision=? WHERE instance=? AND reply_to=?",
                params![revision, key, message],
            )?;
        }
        db.execute(
            "UPDATE messages SET content=?,revision=? WHERE id=?",
            params![serde_json::to_string(&content)?, revision, message],
        )?;
    }
    db.execute("DELETE FROM message_uploads WHERE upload_id=?", [upload])?;
    Ok(())
}
