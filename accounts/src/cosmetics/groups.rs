//! A binding owns only the grants it created. A distribution takes a snapshot
//! and creates personal grants that survive membership and role changes.
use super::{Grant, issue, withdraw};
use crate::{
    Error, Result, events,
    policy::{Actor, Permissions as P},
};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Bind,
    Individual,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Distribution {
    role_id: i64,
    cosmetic_id: i64,
    expires_at: Option<i64>,
    mode: Mode,
}

pub fn list(db: &Connection, now: i64, actor: &Actor) -> Result<Value> {
    actor.require(P::COSMETICS_GRANT)?;
    // Grant-only administrators do not get the permission masks or roster.
    let roles=db.prepare("SELECT r.id,r.name,(SELECT COUNT(*) FROM active_role_members m WHERE m.role=r.id)
        FROM roles r ORDER BY r.priority DESC,r.id")?
        .query_map([],|r|Ok(json!({"id":r.get::<_,i64>(0)?,"name":r.get::<_,String>(1)?,"members":r.get::<_,i64>(2)?})))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let grants=db.prepare("SELECT b.id,b.role,b.cosmetic,c.name,b.expires_at FROM role_cosmetics b
        JOIN cosmetics c ON c.id=b.cosmetic WHERE b.expires_at IS NULL OR b.expires_at>? ORDER BY b.id DESC")?
        .query_map([now],|r|Ok(json!({"id":r.get::<_,i64>(0)?,"role_id":r.get::<_,i64>(1)?,
            "cosmetic_id":r.get::<_,i64>(2)?,"name":r.get::<_,String>(3)?,"expires_at":r.get::<_,Option<i64>>(4)?})))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"roles":roles,"grants":grants}))
}

pub fn distribute(db: &Connection, now: i64, actor: &Actor, input: Distribution) -> Result<Value> {
    actor.require(P::COSMETICS_GRANT)?;
    let Distribution {
        role_id: role,
        cosmetic_id,
        expires_at,
        mode,
    } = input;
    if expires_at.is_some_and(|e| e <= now) {
        return Err(Error::bad("invalid_expiry"));
    }
    if !db
        .prepare("SELECT 1 FROM roles r,cosmetics c WHERE r.id=? AND c.id=? AND c.active")?
        .exists(params![role, cosmetic_id])?
    {
        return Err(Error::NOT_FOUND);
    }
    let binding = if mode == Mode::Bind {
        db.execute("DELETE FROM role_cosmetics WHERE expires_at<=?", [now])?;
        if db.execute("INSERT INTO role_cosmetics(role,cosmetic,actor,created_at,expires_at) VALUES(?,?,?,?,?)
             ON CONFLICT(role,cosmetic) DO NOTHING",params![role,cosmetic_id,actor.id,now,expires_at])?==0{
            return Err(Error::conflict("role_already_bound"))
        }
        Some(db.last_insert_rowid())
    } else {
        None
    };
    let reference = match binding {
        Some(id) => format!("role:{id}"),
        None => format!("batch:{role}"),
    };
    let grant = Grant {
        cosmetic_id,
        expires_at,
    };
    let mut count = 0;
    // A second snapshot never duplicates an equal or longer personal grant.
    // A binding, plugin or level reward is not a personal grant.
    let mut members=db.prepare("SELECT account FROM active_role_members m WHERE role=?1 AND
        (?2 OR NOT EXISTS(SELECT 1 FROM cosmetic_grants g WHERE g.account=m.account AND g.cosmetic=?3
         AND g.source='admin' AND (g.reference IS NULL OR g.reference GLOB 'batch:*')
         AND g.revoked_at IS NULL AND (g.expires_at IS NULL OR g.expires_at>=?4)))")?;
    let ids = members
        .query_map(
            params![role, binding.is_some(), cosmetic_id, expires_at],
            |r| r.get::<_, i64>(0),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for user in ids {
        issue(db, now, actor.id, user, &grant, Some(&reference))?;
        count += 1;
    }
    let event = if binding.is_some() {
        "cosmetics.role_bound"
    } else {
        "cosmetics.distributed"
    };
    events::record(
        db,
        now,
        Some(actor.id),
        event,
        role,
        None,
        json!({"cosmetic_id":cosmetic_id,"binding_id":binding,"affected":count,"expires_at":expires_at}),
    )?;
    Ok(json!({"id":binding,"affected":count}))
}

// Used by registration, re-enabling, manual role changes and plugin rewards.
pub(crate) fn sync_member(db: &Connection, now: i64, user: i64) -> Result<()> {
    let mut q = db.prepare_cached(
        "SELECT b.id,b.actor,b.cosmetic,b.expires_at FROM role_cosmetics b
       JOIN active_role_members m ON m.role=b.role WHERE m.account=?1
       AND (b.expires_at IS NULL OR b.expires_at>?2) AND NOT EXISTS(
          SELECT 1 FROM cosmetic_grants g WHERE g.account=?1 AND g.source='admin'
          AND g.reference='role:'||b.id AND g.revoked_at IS NULL)",
    )?;
    let bindings = q
        .query_map(params![user, now], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                Grant {
                    cosmetic_id: r.get(2)?,
                    expires_at: r.get(3)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, actor, grant) in bindings {
        issue(db, now, actor, user, &grant, Some(&format!("role:{id}")))?;
    }
    Ok(())
}

pub(crate) fn detach_member(
    db: &Connection,
    now: i64,
    actor: i64,
    user: i64,
    role: i64,
) -> Result<()> {
    let mut q = db.prepare_cached(
        "SELECT id FROM cosmetic_grants WHERE account=? AND source='admin' AND revoked_at IS NULL
        AND reference IN(SELECT 'role:'||id FROM role_cosmetics WHERE role=?)",
    )?;
    let ids = q
        .query_map(params![user, role], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in ids {
        withdraw(db, now, actor, id)?;
    }
    Ok(())
}

fn detach(db: &Connection, now: i64, actor: i64, binding: i64) -> Result<usize> {
    let (role, cosmetic): (i64, i64) = db.query_row(
        "DELETE FROM role_cosmetics WHERE id=? RETURNING role,cosmetic",
        [binding],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let ids=db.prepare_cached("SELECT id FROM cosmetic_grants WHERE source='admin' AND reference=? AND revoked_at IS NULL")?
        .query_map([format!("role:{binding}")],|r|r.get::<_,i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for id in &ids {
        withdraw(db, now, actor, *id)?;
    }
    events::record(
        db,
        now,
        Some(actor),
        "cosmetics.role_unbound",
        role,
        None,
        json!({"binding_id":binding,"cosmetic_id":cosmetic,"affected":ids.len()}),
    )?;
    Ok(ids.len())
}
pub fn revoke(db: &Connection, now: i64, actor: &Actor, binding: i64) -> Result<Value> {
    actor.require(P::COSMETICS_GRANT)?;
    Ok(json!({"affected":detach(db,now,actor.id,binding)?}))
}
pub(crate) fn detach_role(db: &Connection, now: i64, actor: i64, role: i64) -> Result<()> {
    let bindings = db
        .prepare("SELECT id FROM role_cosmetics WHERE role=?")?
        .query_map([role], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for binding in bindings {
        detach(db, now, actor, binding)?;
    }
    Ok(())
}
