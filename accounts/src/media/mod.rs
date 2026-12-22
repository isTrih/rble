//! A complete media group is published together. S3 calls never hold the
//! registry mutex. Permissions and session validity are checked again after I/O.
mod assets;
pub(crate) mod files;
mod storage;
mod validation;
pub(crate) use assets::{PersonalImage, Slot, asset, avatar_id, select_picture};
pub use storage::{Storage, StorageConfig};

use crate::{
    Error, Result, Service, auth, chat, events,
    policy::{Actor, Permissions as P},
    security::random_key,
    users::Page,
};
use axum::http::StatusCode;
use rble_protocol::media::{Media, Object, Purpose, Reservation, Ticket, Upload, safe_file_name};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::time::Duration;

const OFF: Error = Error::new(StatusCode::SERVICE_UNAVAILABLE, "media_disabled");
const EXPIRED: Error = Error::new(StatusCode::GONE, "upload_expired");
const CONFIRM_WINDOW: i64 = 900;

fn authorize(db: &Connection, now: i64, a: &Actor, upload: &Upload) -> Result<()> {
    if upload.purpose == Purpose::ChannelIcon {
        a.require(P::CHANNELS_MANAGE)?;
        crate::directory::channel(db, upload.channel.as_deref().ok_or(validation::BAD)?)?;
        return Ok(());
    }
    if upload.purpose == Purpose::File {
        return files::authorize(
            db,
            now,
            a,
            upload.channel.as_deref().ok_or(validation::BAD)?,
        );
    }
    if let Some(instance) = &upload.channel {
        return chat::require_upload(db, now, a, instance);
    }
    a.require(match upload.purpose {
        Purpose::Avatar | Purpose::ProfileCover | Purpose::Image | Purpose::Video => {
            P::MEDIA_UPLOAD
        }
        Purpose::Cosmetic => P::COSMETICS_MANAGE,
        Purpose::Icon | Purpose::Theme => P::CONFIG_PUBLISH,
        Purpose::Release | Purpose::Patch => P::RELEASE_PUBLISH,
        Purpose::File | Purpose::ChannelIcon => return Err(validation::BAD),
    })
}

fn usage(db: &Connection, now: i64, user: i64) -> Result<(u64, u64, u32)> {
    Ok(db.query_row(
        "SELECT coalesce(sum(bytes) FILTER(WHERE state='confirmed'),0),
         coalesce(sum(bytes) FILTER(WHERE state!='confirmed'),0),
         count(*) FILTER(WHERE state!='confirmed')
         FROM upload_intents WHERE owner=?1 AND (state='confirmed' OR (state IN ('pending','publishing') AND expires_at>?2))",
        params![user,now],|r|Ok((r.get::<_,i64>(0)? as u64,r.get::<_,i64>(1)? as u64,r.get(2)?)))?)
}

struct Pending {
    input: Upload,
    staged: String,
    destination: String,
}

enum Confirmation {
    Publish(Pending, i64),
    AlreadyDone(Media),
}

impl Pending {
    fn reserve(
        &self,
        db: &Connection,
        now: i64,
        a: &Actor,
        storage: &Storage,
        bytes: u64,
    ) -> Result<Ticket> {
        if !a.unmetered {
            let (used, reserved, count) = usage(db, now, a.id)?;
            if bytes > storage.quota.saturating_sub(used.saturating_add(reserved)) {
                return Err(Error::new(StatusCode::PAYLOAD_TOO_LARGE, "quota_exceeded"));
            }
            if count >= 8
                || db.query_row(
                    "SELECT count(*) FROM upload_intents WHERE owner=? AND created_at>?",
                    params![a.id, now - 60],
                    |r| r.get::<_, u32>(0),
                )? >= 20
            {
                return Err(Error::RATE);
            }
        }
        // Inside the same immediate transaction as the reservation. Do not
        // free space promised to an outstanding upload or a pending deletion.
        if let Some(limit) = storage.total_quota {
            let allocated = db.query_row(
                "SELECT coalesce(sum(bytes),0) FROM upload_intents
                 WHERE state='confirmed' OR cleanup_after IS NOT NULL
                    OR (state IN ('pending','publishing') AND expires_at>?1)",
                [now],
                |row| row.get::<_, i64>(0),
            )?;
            if bytes > limit.saturating_sub(allocated as u64) {
                return Err(Error::new(StatusCode::PAYLOAD_TOO_LARGE, "storage_full"));
            }
        }
        let confirm_until = now + CONFIRM_WINDOW;
        db.execute("INSERT INTO upload_intents(owner,request,bytes,staged,destination,created_at,expires_at)
            VALUES(?,?,?,?,?,?,?)",params![a.id,serde_json::to_string(&self.input)?,bytes as i64,self.staged,self.destination,now,confirm_until])?;
        let id = db.last_insert_rowid();
        let uploads = self
            .input
            .parts()
            .map(|(kind, file)| storage.grant(&format!("{}/{kind}", self.staged), kind, file))
            .collect::<Result<_>>()?;
        events::record(
            db,
            now,
            Some(a.id),
            "media.reserved",
            id,
            None,
            json!({"bytes":bytes,"purpose":self.input.purpose}),
        )?;
        Ok(Ticket {
            id,
            expires_at: now + storage::PUT_TTL.as_secs() as i64,
            confirm_until,
            uploads,
        })
    }

    async fn publish(&self, storage: &Storage) -> Result<Vec<(String, String, String)>> {
        let publish = async |kind: &str, file: &rble_protocol::media::FileMeta| {
            let key = format!("{}/{kind}", self.destination);
            let etag = storage
                .publish(&format!("{}/{kind}", self.staged), &key, file)
                .await?;
            Ok::<_, Error>((kind.to_owned(), key, etag))
        };
        let mut parts = self.input.parts();
        let (kind, file) = parts.next().ok_or(Error::INTERNAL)?;
        let first = publish(kind, file);
        if let Some((kind, file)) = parts.next() {
            let (a, b) = tokio::try_join!(first, publish(kind, file))?;
            Ok(vec![a, b])
        } else {
            Ok(vec![first.await?])
        }
    }
}

pub(crate) fn media(db: &Connection, id: i64, base: &str) -> Result<Media> {
    let (request, confirmed_at): (String, i64) = db.query_row(
        "SELECT request,confirmed_at FROM upload_intents WHERE id=? AND state='confirmed'",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let input: Upload = serde_json::from_str(&request)?;
    let mut query =
        db.prepare_cached("SELECT object_key FROM media_objects WHERE upload_id=? AND kind=?")?;
    let objects = input
        .parts()
        .map(|(kind, file)| {
            Ok(Object {
                kind: kind.into(),
                metadata: file.clone(),
                key: query.query_row(params![id, kind], |r| r.get(0))?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Media {
        id,
        purpose: input.purpose,
        objects,
        public_base_url: base.to_owned(),
        confirmed_at,
    })
}

fn claim(db: &Connection, now: i64, actor: &Actor, id: i64, base: &str) -> Result<Confirmation> {
    let (raw, staged, destination, expires, state, lease) = db.query_row(
        "SELECT request, staged, destination, expires_at, state, lease_until
           FROM upload_intents WHERE owner=? AND id=?",
        params![actor.id, id],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
            ))
        },
    )?;
    if state == "confirmed" {
        return Ok(Confirmation::AlreadyDone(media(db, id, base)?));
    }
    if expires <= now || !matches!(state.as_str(), "pending" | "publishing") {
        return Err(EXPIRED);
    }
    if lease > now {
        return Err(Error::conflict("confirmation_in_progress"));
    }
    let input: Upload = serde_json::from_str(&raw)?;
    authorize(db, now, actor, &input)?;
    let attempt = db.query_row(
        "UPDATE upload_intents SET state='publishing', lease_until=?, attempt=attempt+1
           WHERE id=? RETURNING attempt",
        params![now + 25, id],
        |r| r.get(0),
    )?;
    Ok(Confirmation::Publish(
        Pending {
            input,
            staged,
            destination,
        },
        attempt,
    ))
}

struct Published {
    id: i64,
    attempt: i64,
    input: Upload,
    parts: Vec<(String, String, String)>,
}

impl Published {
    fn finalize(self, db: &Connection, now: i64, actor: &Actor, base: &str) -> Result<Media> {
        authorize(db, now, actor, &self.input)?;
        let changed = db.execute(
            "UPDATE upload_intents SET state='confirmed', confirmed_at=?1, lease_until=0
             WHERE id=?2 AND owner=?3 AND attempt=?4 AND state='publishing'
               AND expires_at>?1 AND lease_until>?1",
            params![now, self.id, actor.id, self.attempt],
        )?;
        if changed != 1 {
            return Err(EXPIRED);
        }
        for (kind, key, etag) in self.parts {
            db.execute(
                "INSERT INTO media_objects(upload_id,kind,object_key,etag) VALUES(?,?,?,?)",
                params![self.id, kind, key, etag],
            )?;
        }
        if self.input.purpose == Purpose::File {
            files::notify(
                db,
                now,
                actor,
                self.input.channel.as_deref().ok_or(validation::BAD)?,
                self.id,
                "file.added",
            )?;
        }
        events::record(
            db,
            now,
            Some(actor.id),
            "media.confirmed",
            self.id,
            Some(actor.id),
            json!({"purpose":self.input.purpose}),
        )?;
        media(db, self.id, base)
    }
}

/// Hash and all variant metadata must match. Private and public destinations
/// are separate namespaces, even when the same person uploads identical bytes.
fn reusable(
    db: &Connection,
    now: i64,
    a: &Actor,
    input: &Upload,
    private: bool,
) -> Result<Option<i64>> {
    let cross_room = input.channel.is_some()
        && matches!(
            input.purpose,
            Purpose::Image | Purpose::Video | Purpose::File
        );
    let mut statement = db.prepare_cached(
        "SELECT id,json_extract(request,'$.channel') FROM upload_intents
        WHERE owner=?1 AND state='confirmed'
        AND json_extract(request,'$.primary.sha256')=?2 AND json_extract(request,'$.purpose')=?3
        AND json_extract(request,'$.primary')=json_extract(?4,'$.primary')
        AND json_extract(request,'$.variant') IS json_extract(?4,'$.variant')
        AND (destination LIKE 'private/%')=?5
        AND (?6 OR json_extract(request,'$.channel') IS ?7)
        ORDER BY (json_extract(request,'$.channel') IS ?7) DESC,id DESC LIMIT 8",
    )?;
    let mut rows = statement.query(params![
        a.id,
        input.primary.sha256,
        json!(input.purpose).as_str(),
        serde_json::to_string(input)?,
        private,
        cross_room,
        input.channel
    ])?;
    while let Some(r) = rows.next()? {
        let id = r.get(0)?;
        let source: Option<String> = r.get(1)?;
        let allowed = match (input.purpose, source.as_deref()) {
            (Purpose::File, _) => files::can_reuse(db, now, a, id)?,
            (_, Some(key)) => {
                input.channel.as_deref() == Some(key)
                    || chat::subscription(db, now, a, key)? == Some(true)
            }
            (_, None) => input.channel.is_none(),
        };
        if allowed {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

impl Service {
    pub fn with_media(mut self, storage: Option<Storage>) -> Self {
        self.media = storage.map(Arc::new);
        self
    }
    pub fn media_enabled(&self) -> bool {
        self.media.is_some()
    }

    pub(crate) async fn request_media(&self, token: String, input: Upload) -> Result<Ticket> {
        match self.prepare_media(token, input, None, false).await? {
            Reservation::Upload { ticket } => Ok(ticket),
            _ => Err(Error::INTERNAL),
        }
    }

    pub(crate) async fn prepare_media(
        &self,
        token: String,
        input: Upload,
        name: Option<String>,
        reuse: bool,
    ) -> Result<Reservation> {
        let storage = self.media.clone().ok_or(OFF)?;
        let unmetered = self.unmetered_members;
        self.write(move |db, now| {
            let actor = auth::member(db, now, &token, unmetered)?;
            let bytes = validation::validate(&input)?;
            authorize(db, now, &actor, &input)?;
            if name.is_some() != (input.purpose == Purpose::File)
                || name.as_ref().is_some_and(|s| !safe_file_name(s))
            {
                return Err(Error::bad("invalid_file_name"));
            }
            let private = matches!(input.purpose, Purpose::File | Purpose::ChannelIcon)
                || match input.channel.as_deref() {
                    Some(key) => chat::direct::is_private(db, key)?,
                    None => false,
                };
            let existing = if reuse {
                reusable(db, now, &actor, &input, private)?
            } else {
                None
            };
            let channel = input.channel.clone();
            let (upload, plan) = if let Some(id) = existing {
                (
                    id,
                    Reservation::Reused {
                        media: media(db, id, &storage.public_base)?,
                    },
                )
            } else {
                let prefix = if private { "private" } else { "media" };
                let pending = Pending {
                    input,
                    staged: format!("incoming/{}", random_key()),
                    destination: format!("{prefix}/{}", random_key()),
                };
                let ticket = pending.reserve(db, now, &actor, &storage, bytes)?;
                (ticket.id, Reservation::Upload { ticket })
            };
            if let Some(name) = name {
                let key = channel.as_deref().ok_or(validation::BAD)?;
                files::add(db, now, &actor, key, upload, &name, existing.is_some())?;
            }
            Ok(plan)
        })
        .await
    }

    pub(crate) async fn confirm_media(&self, token: String, id: i64) -> Result<Media> {
        let storage = self.media.clone().ok_or(OFF)?;
        let _permit = storage.slots.try_acquire().map_err(|_| Error::BUSY)?;
        let check = token.clone();
        let base = storage.public_base.clone();
        let claimed = self
            .write(move |db, now| {
                let actor = auth::authenticate(db, now, &check)?;
                claim(db, now, &actor, id, &base)
            })
            .await?;
        let (pending, attempt) = match claimed {
            Confirmation::Publish(p, attempt) => (p, attempt),
            Confirmation::AlreadyDone(existing) => return Ok(existing),
        };
        let published = tokio::time::timeout(Duration::from_secs(12), pending.publish(&storage))
            .await
            .unwrap_or(Err(Error::BUSY));
        let base = storage.public_base.clone();
        let result = self
            .write(move |db, now| {
                let published = Published {
                    id,
                    attempt,
                    input: pending.input,
                    parts: published?,
                };
                let actor = auth::authenticate(db, now, &token)?;
                published.finalize(db, now, &actor, &base)
            })
            .await;
        if result.is_err() {
            // Never release a newer lease, even if our request was paused
            // beyond its timeout and another device has since retried.
            self.write(move |db, _| {
                db.execute(
                    "UPDATE upload_intents SET lease_until=0 WHERE id=? AND attempt=? AND state='publishing'",
                    params![id,attempt],
                )?;
                Ok(())
            }).await?;
        }
        result
    }

    pub(crate) async fn read_media(&self, token: String, id: i64) -> Result<Media> {
        let storage = self.media.clone().ok_or(OFF)?;
        self.read(move |db,now|{
            let a=auth::authenticate(db,now,&token)?;
            let (owner,private,kind):(i64,bool,String)=db.query_row(
                "SELECT owner,destination LIKE 'private/%',json_extract(request,'$.purpose') FROM upload_intents WHERE id=? AND state='confirmed'",
                [id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
            if kind=="channel_icon" {
                if a.id!=owner && !crate::directory::can_read_icon(db,now,&a,id)? {
                    return Err(Error::NOT_FOUND)
                }
            } else if kind=="file" || (a.id!=owner && (private || !a.permissions.contains(P::MEDIA_MANAGE))
                && !chat::can_read_upload(db,now,&a,id)?){return Err(Error::NOT_FOUND)}
            media(db,id,&storage.public_base)
        }).await
    }

    pub(crate) async fn read_part(
        &self,
        token: String,
        id: i64,
        kind: String,
        offset: u64,
    ) -> Result<rble_protocol::media::Download> {
        let storage = self.media.as_ref().ok_or(OFF)?;
        let media = self.read_media(token, id).await?;
        let object = media
            .objects
            .iter()
            .find(|o| o.kind == kind)
            .ok_or(Error::NOT_FOUND)?;
        files::sign(storage, object, offset)
    }

    /// Storage settings are never projected into an API response.
    pub(crate) fn media_status(&self, db: &Connection, now: i64, actor: &Actor) -> Result<Value> {
        let (used, reserved, count) = usage(db, now, actor.id)?;
        Ok(
            json!({"enabled":self.media_enabled(),"quota_bytes":self.media.as_ref().map_or(0,|s|s.member_quota(actor)),
            "used_bytes":used,"reserved_bytes":reserved,"pending":count,
            "public_base_url":self.media.as_ref().map(|s|s.public_base.as_str())}),
        )
    }

    pub async fn clean_media(self) {
        let Some(storage) = &self.media else { return };
        loop {
            let _ = self.write(expire).await;
            let next=self.read(|db,now|{
                let mut stmt=db.prepare("SELECT id,destination,request FROM upload_intents
                    WHERE cleanup_after<=?1 AND state IN ('removed','expired') ORDER BY cleanup_after LIMIT 12")?;
                let rows=stmt.query_map([now],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            }).await;
            for (id, root, raw) in next.unwrap_or_default() {
                let Ok(request) = serde_json::from_str::<Upload>(&raw) else {
                    continue;
                };
                let mut done = true;
                for (kind, _) in request.parts() {
                    done &= storage.remove(&format!("{root}/{kind}")).await.is_ok();
                }
                let _=self.write(move|db,now|{
                    db.execute("UPDATE upload_intents SET cleanup_after=? WHERE id=? AND state IN ('expired','removed')",
                        params![(!done).then_some(now+300),id])?;
                    Ok(())
                }).await;
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    }
}

fn expire(db: &Connection, now: i64) -> Result<()> {
    let mut stmt=db.prepare("SELECT id,owner FROM upload_intents WHERE state IN ('pending','publishing') AND expires_at<=? LIMIT 128")?;
    let rows = stmt
        .query_map([now], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, owner) in rows {
        db.execute("UPDATE upload_intents SET cleanup_after=CASE WHEN state='publishing' THEN ? END,state='expired' WHERE id=?",params![now+60,id])?;
        events::record(db, now, None, "media.expired", id, Some(owner), json!({}))?;
    }
    db.execute("DELETE FROM upload_intents WHERE state='expired' AND cleanup_after IS NULL AND expires_at<?",[now-86_400])?;
    Ok(())
}

pub(crate) fn list(
    db: &Connection,
    now: i64,
    actor: &Actor,
    page: Page,
    storage: Option<&Storage>,
) -> Result<Value> {
    actor.require(P::MEDIA_MANAGE)?;
    let limit = page.limit()?;
    let owner = if page.q.is_empty() {
        None
    } else {
        Some(
            page.q
                .parse::<i64>()
                .ok()
                .filter(|i| *i > 0)
                .ok_or(Error::bad("invalid_owner"))?,
        )
    };
    let totals = db.query_row(
        "SELECT coalesce(sum(bytes) FILTER (WHERE state='confirmed'),0),
                coalesce(sum(bytes) FILTER (WHERE state IN ('pending','publishing') AND expires_at>?1),0),
                count(cleanup_after)
           FROM upload_intents WHERE (?2 IS NULL OR owner=?2)",
        params![now,owner], |r| Ok(json!({
            "used_bytes": r.get::<_,i64>(0)?,
            "reserved_bytes": r.get::<_,i64>(1)?,
            "awaiting_cleanup": r.get::<_,i64>(2)?,
            "user_quota_bytes":storage.map(|s|s.member_quota(actor)),
            "total_quota_bytes":storage.and_then(|s|s.total_quota)
        })),
    )?;
    let mut stmt=db.prepare("SELECT id,owner,state,bytes,json_extract(request,'$.purpose'),created_at,confirmed_at,cleanup_after
        FROM upload_intents WHERE id>? AND (?2 IS NULL OR owner=?2) ORDER BY id LIMIT ?3")?;
    let rows=stmt.query_map(params![page.cursor,owner,limit],|r|Ok(json!({
        "id":r.get::<_,i64>(0)?,"owner":r.get::<_,i64>(1)?,"state":r.get::<_,String>(2)?,"bytes":r.get::<_,i64>(3)?,
        "purpose":r.get::<_,String>(4)?,"created_at":r.get::<_,i64>(5)?,"confirmed_at":r.get::<_,Option<i64>>(6)?,
        "cleanup_pending":r.get::<_,Option<i64>>(7)?.is_some()
    })))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"items":rows,"totals":totals}))
}

pub(crate) fn remove(db: &Connection, now: i64, actor: &Actor, id: i64) -> Result<Value> {
    actor.require(P::MEDIA_MANAGE)?;
    let user: i64 = db.query_row(
        "UPDATE upload_intents SET state='removed',cleanup_after=?
        WHERE id=? AND state='confirmed' RETURNING owner",
        params![now, id],
        |r| r.get(0),
    )?;
    crate::directory::withdraw_icon(db, now, actor, id)?;
    assets::withdraw(db, now, actor, id)?;
    crate::config::withdrawn(db, now, id)?;
    chat::remove_upload(db, now, actor, id)?;
    events::record(
        db,
        now,
        Some(actor.id),
        "media.removed",
        id,
        Some(user),
        json!({}),
    )?;
    Ok(json!({"id":id}))
}
