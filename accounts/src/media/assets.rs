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
use rble_protocol::{config::Resources, media::Purpose};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PersonalImage {
    upload_id: i64,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Slot {
    Avatar,
    Cover,
}

impl Slot {
    // Identifiers come only from this enum, never from request fields.
    fn table(self) -> &'static str {
        match self {
            Self::Avatar => "personal_avatars",
            Self::Cover => "personal_covers",
        }
    }

    fn purpose(self) -> Purpose {
        match self {
            Self::Avatar => Purpose::Avatar,
            Self::Cover => Purpose::ProfileCover,
        }
    }

    pub(crate) fn selected(self, db: &Connection, account: i64) -> Result<Option<i64>> {
        Ok(db
            .prepare_cached(&format!(
                "SELECT asset_id FROM {} WHERE account=? AND selected=1",
                self.table()
            ))?
            .query_row([account], |r| r.get(0))
            .optional()?)
    }
}

pub(crate) fn avatar_id(
    db: &Connection,
    account: i64,
    equipped: Option<i64>,
) -> Result<Option<i64>> {
    if equipped.is_some() {
        return Ok(equipped);
    }
    Slot::Avatar.selected(db, account)
}

pub(crate) fn asset(db: &Connection, id: i64) -> Result<Value> {
    let (raw, revision, cosmetic, cover): (String, i64, Option<String>, bool) = db
        .prepare_cached(
            "SELECT a.descriptor,a.revision,CASE WHEN c.id IS NOT NULL THEN
           json_object('id',c.id,'kind',c.kind,'revision',c.revision,'description',c.description,'style',json(c.style)) END
          ,p.asset_id IS NOT NULL
         FROM assets a LEFT JOIN cosmetics c ON c.asset_id=a.id AND c.active
         LEFT JOIN personal_covers p ON p.asset_id=a.id AND p.selected=1
         WHERE a.id=?1 AND (c.id IS NOT NULL OR EXISTS (SELECT 1 FROM accounts u WHERE u.id=p.account AND NOT u.disabled) OR EXISTS (
             SELECT 1 FROM personal_avatars p JOIN accounts u ON p.account=u.id
             WHERE p.asset_id=?1 AND p.selected AND NOT u.disabled))",
        )?
        .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
    let descriptor: Value = serde_json::from_str(&raw)?;
    let cosmetic = cosmetic
        .as_deref()
        .map(serde_json::from_str::<Value>)
        .transpose()?;
    if descriptor.is_null() && cosmetic.as_ref().is_some_and(|c| c["kind"] == "title") {
        return Ok(
            json!({"id":id, "revision":revision, "asset":null, "static_file":null,
            "cosmetic":cosmetic, "resources":{}}),
        );
    }
    // Only follow confirmed upload groups bound when the asset was saved.
    // A descriptor is never an authority to read arbitrary object metadata.
    let mut files = Resources::new();
    let mut q = db.prepare_cached(
        "SELECT o.object_key, json_extract(i.request, CASE o.kind
             WHEN 'primary' THEN '$.primary' ELSE '$.variant' END)
         FROM media_objects o JOIN upload_intents i ON i.id=o.upload_id
         WHERE o.upload_id IN (
           SELECT upload_id FROM cosmetic_media WHERE cosmetic=?1
           UNION ALL SELECT upload_id FROM personal_avatars WHERE asset_id=?2 AND selected
           UNION ALL SELECT upload_id FROM personal_covers WHERE asset_id=?2 AND selected)
         AND i.state='confirmed' AND o.kind IN ('primary','animated')
         AND json_extract(i.request,'$.purpose') IN ('cosmetic','avatar','profile_cover')",
    )?;
    let mut rows = q.query(params![
        cosmetic.as_ref().and_then(|c| c["id"].as_i64()),
        id
    ])?;
    while let Some(row) = rows.next()? {
        files.insert(
            row.get(0)?,
            serde_json::from_str(&row.get::<_, String>(1)?)?,
        );
    }
    let primary = descriptor["static_key"].as_str().ok_or(Error::INTERNAL)?;
    Ok(
        json!({"id":id,"revision":revision,"asset":descriptor,"profile_cover":cover,
        "static_file":files.get(primary),"cosmetic":cosmetic,"resources":files}),
    )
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

pub(crate) fn select_picture(
    db: &Connection,
    now: i64,
    actor: &Actor,
    slot: Slot,
    input: Option<PersonalImage>,
) -> Result<Value> {
    let account = actor.id;
    let existing = slot.selected(db, account)?;
    let table = slot.table();
    let mut selected = None;
    if let Some(PersonalImage { upload_id }) = input {
        actor.require(Permissions::MEDIA_UPLOAD)?;
        if !db
            .prepare(
                "SELECT 1 FROM upload_intents WHERE id=? AND owner=? AND state='confirmed'
             AND json_extract(request,'$.purpose')=?",
            )?
            .exists(params![upload_id, account, json!(slot.purpose()).as_str()])?
        {
            return Err(Error::NOT_FOUND);
        }
        let current: Option<i64> = db
            .query_row(
                &format!("SELECT asset_id FROM {table} WHERE upload_id=?"),
                [upload_id],
                |r| r.get(0),
            )
            .optional()?;
        let asset_id = if let Some(asset_id) = current {
            asset_id
        } else {
            let item = media(db, upload_id, "")?;
            let descriptor = AssetDescriptor::from_media(&item, slot.purpose())?;
            db.execute(
                "INSERT INTO assets(descriptor,created_at) VALUES(?,?)",
                params![serde_json::to_string(&descriptor)?, now],
            )?;
            let id = db.last_insert_rowid();
            db.execute(
                &format!(
                    "INSERT INTO {table}(upload_id,account,asset_id,selected) VALUES(?,?,?,0)"
                ),
                params![upload_id, account, id],
            )?;
            id
        };
        selected = Some(asset_id);
    }
    let unequipped = slot == Slot::Avatar
        && db.execute(
            "DELETE FROM equipped_cosmetics WHERE account=? AND kind='avatar'",
            [account],
        )? > 0;
    if existing != selected {
        db.execute(
            &format!("UPDATE {table} SET selected=0 WHERE account=? AND selected=1"),
            [account],
        )?;
        if let Some(id) = selected {
            db.execute(
                &format!("UPDATE {table} SET selected=1 WHERE account=? AND asset_id=?"),
                params![account, id],
            )?;
        }
    }
    if existing != selected || unequipped {
        changed(db, now, account, account)?;
    }
    Ok(json!({"user":users::profile(db,now,actor)?}))
}

pub(super) fn withdraw(db: &Connection, now: i64, actor: &Actor, upload: i64) -> Result<()> {
    for slot in [Slot::Avatar, Slot::Cover] {
        let account: Option<i64> = db
            .query_row(
                &format!(
                    "UPDATE {} SET selected=0 WHERE upload_id=? AND selected RETURNING account",
                    slot.table()
                ),
                [upload],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = account {
            changed(db, now, actor.id, id)?;
        }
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
