use crate::{Result, security::random_key};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

/// Public data only. An absent recipient means internal/admin only, never broadcast.
pub fn record(
    db: &Connection,
    now: i64,
    actor: Option<i64>,
    action: &str,
    target: i64,
    recipient: Option<i64>,
    payload: Value,
) -> Result<()> {
    let request_id = random_key();
    db.prepare_cached(
        "INSERT INTO audit_log(at,actor,action,target,request_id) VALUES(?,?,?,?,?)",
    )?
    .execute(params![now, actor, action, target, request_id])?;
    let category = action.split('.').next().unwrap_or("unknown");
    let revision = db.last_insert_rowid();
    db.prepare_cached("INSERT INTO outbox(event_id,type,occurred_at,actor,aggregate_type,aggregate_id,aggregate_revision,request_id,payload,recipient)
        VALUES(?,?,?,?,?,?,?,?,?,?)")?.execute(params![random_key(),action,now,actor,category,target,revision,request_id,payload.to_string(),recipient])?;
    Ok(())
}

/// The private grant/profile event stays with its recipient. For a public
/// change, send the active room a separate invalidation containing only the
/// member id and revision. The destination comes from verified voice state.
pub fn appearance(db: &Connection, now: i64, user: i64) -> Result<()> {
    db.execute(
        "INSERT INTO outbox(event_id,type,occurred_at,aggregate_type,aggregate_id,
         aggregate_revision,request_id,payload,channel_instance)
         SELECT ?1,'appearance.changed',?2,'appearance',v.account,a.profile_revision,?3,'{}',v.instance
         FROM voice_sessions v JOIN accounts a ON a.id=v.account
         JOIN channels c ON c.instance=v.instance AND c.server=v.server
         WHERE v.account=?4 AND v.server=1 AND v.joined_at IS NOT NULL AND v.last_seen>?2-5
         AND NOT a.disabled AND NOT c.archived",
        params![random_key(),now,random_key(),user],
    )?;
    Ok(())
}

pub fn latest(db: &Connection) -> Result<i64> {
    Ok(
        db.query_row("SELECT coalesce(max(cursor),0) FROM outbox", [], |r| {
            r.get(0)
        })?,
    )
}

/// Scan a bounded number of rows per SQLite turn. Even when all 64 events
/// are private to another channel the cursor must advance by the rows scanned.
pub fn visible(
    db: &Connection,
    actor: &crate::policy::Actor,
    now: i64,
    cursor: i64,
) -> Result<(Vec<Value>, i64)> {
    let mut stmt=db.prepare_cached("SELECT cursor,event_id,schema_version,type,occurred_at,aggregate_type,aggregate_id,aggregate_revision,payload,channel_instance,recipient
        FROM outbox WHERE cursor>?1 ORDER BY cursor LIMIT 64")?;
    let mut allowed = std::collections::HashMap::new();
    let mut rows = stmt.query([cursor])?;
    let mut after = cursor;
    let mut result = Vec::new();
    while let Some(r) = rows.next()? {
        after = r.get(0)?;
        let kind: String = r.get(3)?;
        if let Some(key) = r.get::<_, Option<String>>(9)? {
            let visible = match allowed.entry(key) {
                std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    let grant = crate::chat::subscription(db, now, actor, e.key())?;
                    *e.insert(grant)
                }
            };
            if visible.is_none()
                || (visible == Some(false)
                    && !matches!(
                        kind.as_str(),
                        "appearance.changed" | "presence.changed" | "file.added" | "file.removed"
                    ))
            {
                continue;
            }
        } else if !matches!(
            kind.as_str(),
            "directory.changed" | "config.changed" | "release.changed"
        ) && r.get::<_, Option<i64>>(10)? != Some(actor.id)
        {
            continue;
        }
        let raw: String = r.get(8)?;
        let mut payload = serde_json::from_str::<Value>(&raw).unwrap_or(Value::Null);
        // Personalize only after the live visibility check. A replay after
        // read/withdrawal cannot reconstruct an old notification or its text.
        if matches!(
            kind.as_str(),
            "message.sent" | "message.replied" | "message.edited"
        ) && let Some(instance) = r.get::<_, Option<String>>(9)?
            && let Some(topic) = db
                .prepare_cached(
                    "SELECT m.topic FROM message_mentions n
                JOIN messages m ON m.id=n.message AND m.instance=n.instance
                WHERE n.account=? AND n.instance=? AND n.message=? AND m.content IS NOT NULL",
                )?
                .query_row(params![actor.id, instance, r.get::<_, i64>(6)?], |row| {
                    row.get::<_, Option<i64>>(0)
                })
                .optional()?
        {
            payload["mentioned"] = json!(true);
            payload["instance"] = json!(instance);
            payload["topic"] = json!(topic);
        }
        result.push(json!({"cursor":after,"event_id":r.get::<_,String>(1)?,"schema_version":r.get::<_,i64>(2)?,
            "type":kind,"occurred_at":r.get::<_,i64>(4)?,"aggregate_type":r.get::<_,String>(5)?,
            "aggregate_id":r.get::<_,i64>(6)?,"aggregate_revision":r.get::<_,i64>(7)?,"payload":payload}));
    }
    Ok((result, after))
}
