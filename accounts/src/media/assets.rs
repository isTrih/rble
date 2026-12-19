//! References only. An upload never makes a personal avatar grantable, and
//! removing an upload invalidates all appearances in the same transaction.
use super::media;
use crate::{
    Error, Result,
    cosmetics::AssetDescriptor,
    events,
    policy::{Actor, Permissions},
    users,
};
use rble_protocol::media::Purpose;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Avatar {
    upload_id: i64,
}

pub(crate) fn avatar_id(
    db: &Connection,
    account: i64,
    equipped: Option<i64>,
) -> Result<Option<i64>> {
    if equipped.is_some() {
        return Ok(equipped);
    }
    Ok(db
        .prepare_cached("SELECT asset_id FROM personal_avatars WHERE account=? AND selected=1")?
        .query_row([account], |r| r.get(0))
        .optional()?)
}

pub(crate) fn asset(db: &Connection, id: i64) -> Result<Value> {
    let (raw, revision): (String, i64) = db.query_row(
        "SELECT descriptor,revision FROM assets WHERE id=?1 AND
            (EXISTS (SELECT 1 FROM personal_avatars p JOIN accounts a ON p.account=a.id
               WHERE p.asset_id=?1 AND p.selected AND NOT a.disabled)
             OR EXISTS (SELECT 1 FROM cosmetics WHERE asset_id=?1 AND active))",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let descriptor: Value = serde_json::from_str(&raw)?;
    // Managed assets carry verification data from the confirmed object. A
    // legacy, manually provisioned descriptor has no trusted file digest.
    let file: Option<String> = db
        .query_row(
            "SELECT json_extract(i.request,'$.primary') FROM media_objects o
         JOIN upload_intents i ON i.id=o.upload_id
         WHERE o.object_key=? AND o.kind='primary' AND i.state='confirmed'",
            [descriptor["static_key"].as_str().ok_or(Error::INTERNAL)?],
            |r| r.get(0),
        )
        .optional()?;
    Ok(json!({"id":id,"revision":revision,"asset":descriptor,
        "static_file": file.as_deref().map(serde_json::from_str::<Value>).transpose()?}))
}

fn changed(db: &Connection, now: i64, actor: i64, account: i64) -> Result<()> {
    db.execute(
        "UPDATE accounts SET profile_revision=profile_revision+1 WHERE id=?",
        [account],
    )?;
    events::record(
        db,
        now,
        Some(actor),
        "profile.updated",
        account,
        Some(account),
        json!({}),
    )?;
    events::appearance(db, now, account)
}

pub(crate) fn select_avatar(
    db: &Connection,
    now: i64,
    actor: &Actor,
    input: Option<Avatar>,
) -> Result<Value> {
    let account = actor.id;
    let existing = avatar_id(db, account, None)?;
    let mut selected = None;
    if let Some(Avatar { upload_id }) = input {
        actor.require(Permissions::MEDIA_UPLOAD)?;
        if !db
            .prepare(
                "SELECT 1 FROM upload_intents WHERE id=? AND owner=? AND state='confirmed'
             AND json_extract(request,'$.purpose')='avatar'",
            )?
            .exists(params![upload_id, account])?
        {
            return Err(Error::NOT_FOUND);
        }
        let current: Option<i64> = db
            .query_row(
                "SELECT asset_id FROM personal_avatars WHERE upload_id=?",
                [upload_id],
                |r| r.get(0),
            )
            .optional()?;
        let asset_id = if let Some(asset_id) = current {
            asset_id
        } else {
            let item = media(db, upload_id, "")?;
            let descriptor = AssetDescriptor::from_media(&item, Purpose::Avatar)?;
            db.execute(
                "INSERT INTO assets(descriptor,created_at) VALUES(?,?)",
                params![serde_json::to_string(&descriptor)?, now],
            )?;
            let id = db.last_insert_rowid();
            db.execute(
                "INSERT INTO personal_avatars(upload_id,account,asset_id,selected) VALUES(?,?,?,0)",
                params![upload_id, account, id],
            )?;
            id
        };
        selected = Some(asset_id);
    }
    let unequipped = db.execute(
        "DELETE FROM equipped_cosmetics WHERE account=? AND kind='avatar'",
        [account],
    )?;
    if existing != selected {
        db.execute(
            "UPDATE personal_avatars SET selected=0 WHERE account=? AND selected=1",
            [account],
        )?;
        if let Some(id) = selected {
            db.execute(
                "UPDATE personal_avatars SET selected=1 WHERE account=? AND asset_id=?",
                params![account, id],
            )?;
        }
    }
    if existing != selected || unequipped > 0 {
        changed(db, now, account, account)?;
    }
    Ok(json!({"user":users::profile(db,now,actor)?}))
}

pub(super) fn withdraw(db: &Connection, now: i64, actor: &Actor, upload: i64) -> Result<()> {
    let account:Option<i64>=db.query_row(
        "UPDATE personal_avatars SET selected=0 WHERE upload_id=? AND selected RETURNING account",
        [upload],|r|r.get(0)).optional()?;
    if let Some(id) = account {
        changed(db, now, actor.id, id)?;
    }
    let mut statement = db.prepare(
        "SELECT DISTINCT g.account FROM cosmetic_media m
        JOIN cosmetic_grants g ON m.cosmetic=g.cosmetic JOIN cosmetics c ON c.id=g.cosmetic
        WHERE m.upload_id=?1 AND c.active AND g.revoked_at IS NULL
        AND (g.expires_at IS NULL OR g.expires_at>?2)",
    )?;
    let affected = statement
        .query_map(params![upload, now], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    db.execute(
        "UPDATE cosmetics SET active=0, revision=revision+1
        WHERE active AND id IN (SELECT cosmetic FROM cosmetic_media WHERE upload_id=?)",
        [upload],
    )?;
    db.execute(
        "DELETE FROM equipped_cosmetics WHERE cosmetic IN
        (SELECT cosmetic FROM cosmetic_media WHERE upload_id=?)",
        [upload],
    )?;
    for account in affected {
        changed(db, now, actor.id, account)?;
    }
    Ok(())
}
