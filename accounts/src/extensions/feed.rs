//! Public projection for applications. Never copy the member outbox payload,
//! request ID, diagnostics, invite, credentials or a private conversation.
use super::{Capability, P, Principal, channel};
use crate::{Error, Result, events};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::HashMap;

pub(super) const EVENTS: &[&str] = &[
    "account.registered",
    "profile.level_changed",
    "cosmetics.granted",
    "cosmetics.revoked",
    "cosmetics.expired",
    "cosmetics.equipped",
    "voice.joined",
    "voice.left",
    "voice.channel_changed",
    "voice.duration_recorded",
    "message.sent",
    "message.replied",
    "message.edited",
    "message.withdrawn",
    "message.pinned",
    "message.unpinned",
    "topic.created",
    "topic.updated",
    "file.added",
    "file.removed",
    "config.changed",
    "release.changed",
];

pub(super) fn allowed_event(name: &str) -> bool {
    EVENTS.contains(&name)
}

pub(super) fn channel_event(name: &str) -> bool {
    matches!(
        name.split('.').next(),
        Some("message" | "topic" | "voice" | "file")
    )
}
pub(super) fn permission(name: &str) -> P {
    if channel_event(name) {
        return P::empty();
    }
    match name {
        "config.changed" => P::CONFIG_PUBLISH,
        "release.changed" => P::RELEASE_PUBLISH,
        _ => P::MEMBERS_VIEW,
    }
}

/// The cursor advances over filtered rows too. Re-check current channel access
/// on every page, even when a listener replays a past interval.
pub(crate) fn batch(
    db: &Connection,
    p: &Principal,
    cursor: i64,
    limit: usize,
) -> Result<(Vec<Value>, i64)> {
    let cursor = cursor.max(p.start);
    if cursor > events::latest(db)? || !(1..=32).contains(&limit) {
        return Err(Error::bad("invalid_cursor"));
    }
    let mut stmt=db.prepare_cached("SELECT o.cursor,o.event_id,o.type,o.occurred_at,o.aggregate_id,
        o.aggregate_revision,o.actor,coalesce(o.channel_instance,json_extract(o.payload,'$.instance')),
        json_extract(o.payload,'$.seconds'),EXISTS(SELECT 1 FROM extension_events x WHERE x.cursor=o.cursor)
        FROM outbox o WHERE o.cursor>? ORDER BY o.cursor LIMIT 64")?;
    let mut rows = stmt.query([cursor])?;
    let mut after = cursor;
    let mut items = Vec::new();
    let mut access = HashMap::new();
    let mut bytes = 0;
    while let Some(r) = rows.next()? {
        after = r.get(0)?;
        if r.get::<_, bool>(9)? {
            continue;
        }
        let kind: String = r.get(2)?;
        if !allowed_event(&kind)
            || !p.scope.events.contains(&kind)
            || !p.sponsor.permissions.contains(permission(&kind))
        {
            continue;
        }
        let target: i64 = r.get(4)?;
        let mut payload = json!({});
        if channel_event(&kind) {
            let Some(instance) = r.get::<_, Option<String>>(7)? else {
                continue;
            };
            let voice = kind.starts_with("voice.");
            let granted = match access.entry(instance.clone()) {
                std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    let grant = match p.access(db, &instance, P::empty()) {
                        Ok(number) => Some((number, channel(db, &instance)?.1)),
                        Err(err) if err.status.is_client_error() => None,
                        Err(err) => return Err(err),
                    };
                    *e.insert(grant)
                }
            };
            let Some((number, voice_only)) = granted else {
                continue;
            };
            if !voice && voice_only && !kind.starts_with("file.") {
                continue;
            }
            payload =
                json!({"instance":instance,"channel":number,"member":r.get::<_,Option<i64>>(6)?});
            if voice {
                if kind == "voice.duration_recorded" {
                    payload["seconds"] = json!(r.get::<_, i64>(8)?);
                }
            } else if p.scope.has(Capability::ReadText)
                && matches!(
                    kind.as_str(),
                    "message.sent" | "message.replied" | "message.edited" | "topic.created"
                )
            {
                // Read the current text only, never a deleted or hidden version.
                let text:Option<String>=db.prepare_cached("SELECT json_extract(m.content,'$.text') FROM messages m
                    WHERE m.id=? AND m.instance=? AND m.content IS NOT NULL
                    AND (m.topic IS NULL OR EXISTS(SELECT 1 FROM messages root WHERE root.id=m.topic AND root.content IS NOT NULL))")?
                    .query_row(params![target,instance],|r|r.get(0)).optional()?;
                if let Some(text) = text {
                    payload["text"] = json!(text);
                }
            }
        } else if !matches!(kind.as_str(), "config.changed" | "release.changed") {
            payload["member"] = json!(target);
        }
        bytes += payload["text"].as_str().map_or(0, str::len);
        items.push(json!({"cursor":after,"event_id":r.get::<_,String>(1)?,"schema_version":1,
            "type":kind,"occurred_at":r.get::<_,i64>(3)?,"aggregate_id":target,
            "aggregate_type":kind.split('.').next(),"aggregate_revision":r.get::<_,i64>(5)?,"payload":payload}));
        if items.len() == limit || bytes >= 32 * 1024 {
            return Ok((items, after));
        }
    }
    Ok((items, after))
}
