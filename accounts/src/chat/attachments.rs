//! Storage objects are resolved on demand. A channel grant exists only as long
//! as the referencing post is readable in the member's current policy.
use super::{Room, next, subscription};
use crate::{Error, Result, events, policy::Actor};
use rble_protocol::chat::{Attachment, Content, Run};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;

pub(super) fn link(
    db: &Connection,
    room: &Room,
    author: i64,
    message: i64,
    parts: &[Attachment],
) -> Result<()> {
    if parts.is_empty() {
        return Ok(());
    }
    if !room.access.upload {
        return Err(Error::FORBIDDEN);
    }
    for part in parts {
        let Some(id) = part.upload_id() else { continue };
        let kind = if part.is_video() { "video" } else { "image" };
        let added = db.execute(
            "INSERT INTO message_uploads(message_id,upload_id)
             SELECT ?1,id FROM upload_intents WHERE id=?2 AND owner=?3 AND state='confirmed'
             AND json_extract(request,'$.channel')=?4 AND json_extract(request,'$.purpose')=?5",
            params![message, id, author, room.channel.instance, kind],
        )?;
        if added == 0 {
            return Err(Error::NOT_FOUND);
        }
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
    // Uploads are bound to exactly one instance at issuance, checked again at link.
    let instance: Option<String> = db
        .prepare_cached(
            "SELECT m.instance FROM message_uploads u JOIN messages m ON m.id=u.message_id
         WHERE u.upload_id=? AND m.content IS NOT NULL LIMIT 1",
        )?
        .query_row([upload], |r| r.get(0))
        .optional()?;
    let Some(key) = instance else {
        return Ok(false);
    };
    Ok(subscription(db, now, actor, &key)? == Some(true))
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
