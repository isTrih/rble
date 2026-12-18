use crate::{Result, security::random_key};
use rusqlite::{Connection, params};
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
    db.execute(
        "INSERT INTO audit_log(at,actor,action,target,request_id) VALUES(?,?,?,?,?)",
        params![now, actor, action, target, request_id],
    )?;
    let category = action.split('.').next().unwrap_or("unknown");
    let revision = db.last_insert_rowid();
    db.execute("INSERT INTO outbox(event_id,type,occurred_at,actor,aggregate_type,aggregate_id,aggregate_revision,request_id,payload,recipient)
        VALUES(?,?,?,?,?,?,?,?,?,?)",params![random_key(),action,now,actor,category,target,revision,request_id,payload.to_string(),recipient])?;
    Ok(())
}

pub fn latest(db: &Connection) -> Result<i64> {
    Ok(
        db.query_row("SELECT coalesce(max(cursor),0) FROM outbox", [], |r| {
            r.get(0)
        })?,
    )
}

pub fn visible(
    db: &Connection,
    actor: &crate::policy::Actor,
    now: i64,
    cursor: i64,
) -> Result<Vec<Value>> {
    let room = crate::chat::subscription(db, now, actor)?;
    let mut stmt=db.prepare("SELECT cursor,event_id,schema_version,type,occurred_at,aggregate_type,aggregate_id,aggregate_revision,payload
        FROM outbox WHERE cursor>?3 AND (recipient=?1 OR channel_instance=?2 OR type='directory.changed') ORDER BY cursor LIMIT 64")?;
    let rows=stmt.query_map(params![actor.id,room,cursor],|r|{
        let raw:String=r.get(8)?;
        Ok(json!({"cursor":r.get::<_,i64>(0)?,"event_id":r.get::<_,String>(1)?,"schema_version":r.get::<_,i64>(2)?,
            "type":r.get::<_,String>(3)?,"occurred_at":r.get::<_,i64>(4)?,"aggregate_type":r.get::<_,String>(5)?,
            "aggregate_id":r.get::<_,i64>(6)?,"aggregate_revision":r.get::<_,i64>(7)?,"payload":serde_json::from_str::<Value>(&raw).unwrap_or(Value::Null)}))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
