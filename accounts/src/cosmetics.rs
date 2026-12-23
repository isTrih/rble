use crate::{
    Error, Result, events,
    policy::{Actor, Permissions as P},
    security::valid_text,
    users::Page,
};
use rble_protocol::{
    bubble::BubbleTextBox,
    media::{Media, Purpose},
    slices::{FixedRegions, frame_insets},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn check(ok: bool) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error::bad("invalid_cosmetic"))
    }
}
fn object_key(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 512
        && s.split('/').all(|p| {
            !matches!(p, "" | "." | "..")
                && p.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        })
}
fn color(s: &str) -> bool {
    matches!(s.len(), 7 | 9)
        && s.starts_with('#')
        && s.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
}
#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
struct Render {
    duration_ms: Option<u32>,
    looping: bool,
    opacity: Option<f32>,
    scale: Option<f32>,
    offset_x: Option<f32>,
    offset_y: Option<f32>,
    anchor: Option<[f32; 2]>,
}
impl Render {
    fn validate(&self) -> Result<()> {
        check(
            self.duration_ms
                .is_none_or(|ms| (1..=120_000).contains(&ms))
                && self.opacity.is_none_or(|v| (0.0..=1.0).contains(&v))
                && self.scale.is_none_or(|v| (0.05..=8.0).contains(&v))
                && [self.offset_x, self.offset_y]
                    .into_iter()
                    .flatten()
                    .all(|v| v.abs() <= 4096.)
                && self
                    .anchor
                    .is_none_or(|v| v.into_iter().all(|c| (0.0..=1.0).contains(&c))),
        )
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetDescriptor {
    static_key: String,
    static_format: String,
    animated_key: Option<String>,
    animated_format: Option<String>,
    width: u32,
    height: u32,
    #[serde(default)]
    render: Render,
}
impl AssetDescriptor {
    pub(crate) fn from_media(media: &Media, purpose: Purpose) -> Result<Self> {
        check(media.purpose == purpose)?;
        let primary = media.objects.first().ok_or(Error::NOT_FOUND)?;
        let meta = &primary.metadata;
        let animated = media.objects.get(1);
        let format = match animated.map(|o| o.metadata.mime.as_str()) {
            Some("image/webp") => Some("animated_webp"),
            Some("image/avif") => Some("animated_avif"),
            Some("application/vnd.rive") => Some("rive"),
            Some("application/dotlottie+zip") => Some("dotlottie"),
            Some("video/webm") => Some("webm_alpha"),
            Some("video/quicktime" | "video/mp4") => Some("hevc_alpha"),
            None => None,
            _ => return Err(Error::bad("invalid_cosmetic")),
        };
        let descriptor = Self {
            static_key: primary.key.clone(),
            static_format: meta
                .mime
                .strip_prefix("image/")
                .ok_or(Error::bad("invalid_cosmetic"))?
                .into(),
            animated_key: animated.map(|o| o.key.clone()),
            animated_format: format.map(str::to_owned),
            width: meta.width,
            height: meta.height,
            render: Render {
                duration_ms: animated.map(|o| o.metadata.duration_ms),
                looping: animated.is_some(),
                ..Default::default()
            },
        };
        descriptor.validate()?;
        Ok(descriptor)
    }

    // Allow existing, pre-provisioned keys outside the managed namespace.
    // Managed keys must describe an entire confirmed cosmetic group, including
    // any animation. Never accept private staging keys or mix two groups.
    fn managed_upload(&self, db: &Connection) -> Result<Option<i64>> {
        let keys = std::iter::once(&self.static_key).chain(&self.animated_key);
        let mut managed = false;
        for key in keys {
            check(!key.starts_with("incoming/"))?;
            managed |= key.starts_with("media/");
        }
        if !managed {
            return Ok(None);
        }
        let id = db.query_row(
            "SELECT upload_id FROM media_objects WHERE object_key=? AND kind='primary'",
            [&self.static_key],
            |r| r.get(0),
        )?;
        let verified = Self::from_media(&crate::media::media(db, id, "")?, Purpose::Cosmetic)?;
        check(
            self.static_format == verified.static_format
                && self.animated_key == verified.animated_key
                && self.animated_format == verified.animated_format
                && self.width == verified.width
                && self.height == verified.height,
        )?;
        Ok(Some(id))
    }
    fn validate(&self) -> Result<()> {
        check(
            object_key(&self.static_key)
                && matches!(
                    self.static_format.as_str(),
                    "webp" | "avif" | "png" | "jpeg"
                )
                && (1..=8192).contains(&self.width)
                && (1..=8192).contains(&self.height)
                && self.width * self.height <= 16_777_216,
        )?;
        match (&self.animated_key, &self.animated_format) {
            (None, None) => {}
            (Some(key), Some(format)) => check(
                object_key(key)
                    && key != &self.static_key
                    && matches!(
                        format.as_str(),
                        "rive"
                            | "dotlottie"
                            | "animated_webp"
                            | "animated_avif"
                            | "hevc_alpha"
                            | "webm_alpha"
                    ),
            )?,
            _ => return Err(Error::bad("animation_pair_required")),
        }
        self.render.validate()
    }
}
#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
struct Style {
    text: Option<String>,
    color: Option<String>,
    gradient: Vec<String>,
    text_color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    background_color: Option<String>,
    link_color: Option<String>,
    // Insets are source pixels. Padding remains available to older clients.
    insets: Option<[u16; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fixed_regions: Option<FixedRegions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    frame_outset: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    frame_outsets: Option<[u16; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    frame_links: Option<[bool; 2]>,
    padding: Option<[u16; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text_box: Option<BubbleTextBox>,
    corner: Option<AssetDescriptor>,
    layers: Vec<AssetDescriptor>,
    scale: Option<f32>,
    offset: Option<[f32; 2]>,
}
impl Style {
    fn outsets(&self) -> [u16; 4] {
        self.frame_outsets
            .unwrap_or([self.frame_outset.unwrap_or(16); 4])
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cosmetic {
    kind: String,
    name: String,
    #[serde(default)]
    description: String,
    asset: Option<AssetDescriptor>,
    #[serde(default)]
    style: Style,
    #[serde(default)]
    sort_order: i32,
    #[serde(default = "enabled")]
    active: bool,
}
fn enabled() -> bool {
    true
}
impl Cosmetic {
    fn validate(&self) -> Result<()> {
        if let Some(asset) = &self.asset {
            asset.validate()?;
        } else {
            check(self.kind == "title")?;
        }
        let s = &self.style;
        check(
            valid_text(&self.name, 64)
                && !self.name.trim().is_empty()
                && valid_text(&self.description, 512)
                && s.gradient.len() <= 8
                && s.gradient
                    .iter()
                    .chain(s.color.iter())
                    .chain(s.text_color.iter())
                    .chain(s.background_color.iter())
                    .chain(s.link_color.iter())
                    .all(|v| color(v))
                && s.scale.is_none_or(|v| (0.05..=8.).contains(&v))
                && s.offset.is_none_or(|v| v.iter().all(|x| x.abs() <= 4096.))
                && s.text
                    .as_ref()
                    .is_none_or(|t| !t.trim().is_empty() && valid_text(t, 64)),
        )?;
        if s.background_color.is_some() {
            check(self.kind == "title" && s.text.is_some())?;
        }
        if self.kind != "chat_bubble" {
            check(s.padding.is_none() && s.text_box.is_none() && s.corner.is_none())?;
        }
        if self.kind == "profile_background" {
            let [top, right, bottom, left] = s.outsets();
            let [horizontal, vertical] = s.frame_links.unwrap_or_default();
            check(
                s.frame_outset.is_none_or(|distance| distance <= 48)
                    && s.outsets().into_iter().all(|distance| distance <= 48)
                    && (!horizontal || left == right)
                    && (!vertical || top == bottom),
            )?;
        } else {
            check(
                s.frame_outset.is_none() && s.frame_outsets.is_none() && s.frame_links.is_none(),
            )?;
        }
        match self.kind.as_str() {
            "chat_bubble" | "profile_background" => {
                let asset = self.asset.as_ref().ok_or(Error::bad("invalid_cosmetic"))?;
                let size = [asset.width, asset.height];
                let cuts = match s.insets {
                    Some(cuts) => cuts,
                    None if self.kind == "profile_background" => frame_insets(size),
                    None => return Err(Error::bad("missing_insets")),
                };
                check(s.fixed_regions.unwrap_or_default().fits(size, cuts))?;
            }
            _ => check(s.fixed_regions.is_none() && s.insets.is_none())?,
        }
        if self.kind != "avatar_frame" {
            check(s.layers.is_empty())?
        }
        match self.kind.as_str() {
            "chat_bubble" => {
                check(
                    s.padding
                        .map_or(s.text_box.is_some(), |p| p.iter().all(|v| *v <= 1024))
                        && s.text_color.is_some()
                        && s.link_color.is_some(),
                )?;
                if let Some(corner) = &s.corner {
                    corner.validate()?
                }
            }
            "title" => check(s.text.is_some() || self.asset.is_some())?,
            "avatar_frame" => {
                check(s.layers.len() <= 4)?;
                for layer in &s.layers {
                    layer.validate()?
                }
            }
            "badge" | "avatar" | "profile_background" | "ui_background" => {}
            _ => return Err(Error::bad("invalid_kind")),
        }
        Ok(())
    }
}

pub fn save(
    db: &Connection,
    now: i64,
    actor: &Actor,
    id: Option<i64>,
    mut i: Cosmetic,
) -> Result<Value> {
    actor.require(P::COSMETICS_MANAGE)?;
    i.validate()?;
    if i.kind == "profile_background" {
        // Older clients only know the uniform distance. Reserve the whole frame.
        let edges = i.style.outsets();
        i.style.frame_outsets = Some(edges);
        i.style.frame_outset = edges.into_iter().max();
        i.style.frame_links.get_or_insert([false; 2]);
    }
    if let Some(cell) = i.style.text_box {
        let asset = i.asset.as_ref().ok_or(Error::bad("invalid_cosmetic"))?;
        let (padding, _) = cell
            .projection(asset.width, asset.height)
            .ok_or(Error::bad("invalid_text_box"))?;
        // New editors own the glyph, older readers still get useful margins.
        i.style.padding = Some(padding.map(|v| v.min(32)));
    }
    let mut sources = BTreeSet::new();
    for descriptor in i.asset.iter().chain(&i.style.corner).chain(&i.style.layers) {
        if let Some(upload) = descriptor.managed_upload(db)? {
            sources.insert(upload);
        }
    }
    // Keep the catalog identity stable when adding/removing a title plate.
    // JSON null represents no media. Never invent a placeholder object key.
    let asset = serde_json::to_string(&i.asset)?;
    let style = serde_json::to_string(&i.style)?;
    let id = if let Some(id) = id {
        let asset_id: i64 = db.query_row(
            "SELECT asset_id FROM cosmetics WHERE id=? AND kind=?",
            params![id, i.kind],
            |r| r.get(0),
        )?;
        db.execute(
            "UPDATE assets SET descriptor=?,revision=revision+1 WHERE id=?",
            params![asset, asset_id],
        )?;
        db.execute("UPDATE cosmetics SET name=?,description=?,style=?,sort_order=?,active=?,revision=revision+1 WHERE id=?",
            params![i.name,i.description,style,i.sort_order,i.active,id])?;
        let accounts = db
            .prepare(
                "SELECT DISTINCT g.account, e.account IS NOT NULL
             FROM cosmetic_grants g LEFT JOIN equipped_cosmetics e
             ON e.account=g.account AND e.cosmetic=g.cosmetic
             WHERE g.cosmetic=? AND g.revoked_at IS NULL",
            )?
            .query_map([id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if !i.active {
            db.execute("DELETE FROM equipped_cosmetics WHERE cosmetic=?", [id])?;
        }
        for (account, wearing) in accounts {
            update(
                db,
                now,
                actor.id,
                account,
                "cosmetics.changed",
                json!({"cosmetic_id":id}),
            )?;
            if wearing {
                events::appearance(db, now, account)?;
            }
        }
        id
    } else {
        db.execute(
            "INSERT INTO assets(descriptor,created_at) VALUES(?,?)",
            params![asset, now],
        )?;
        db.execute("INSERT INTO cosmetics(kind,name,description,asset_id,style,sort_order,active) VALUES(?,?,?,?,?,?,?)",
            params![i.kind,i.name,i.description,db.last_insert_rowid(),style,i.sort_order,i.active])?;
        db.last_insert_rowid()
    };
    db.execute("DELETE FROM cosmetic_media WHERE cosmetic=?", [id])?;
    for upload in sources {
        db.execute(
            "INSERT INTO cosmetic_media(cosmetic,upload_id) VALUES(?,?)",
            params![id, upload],
        )?;
    }
    events::record(
        db,
        now,
        Some(actor.id),
        "cosmetics.saved",
        id,
        None,
        json!({"kind":i.kind}),
    )?;
    Ok(json!({"id":id}))
}
pub fn catalog(db: &Connection, actor: &Actor, page: &Page, admin: bool) -> Result<Value> {
    if admin {
        actor.require(P::COSMETICS_MANAGE)?
    }
    let mut q=db.prepare("SELECT c.id,kind,name,description,asset_id,descriptor,style,sort_order,active,c.revision FROM cosmetics c
        JOIN assets a ON a.id=c.asset_id WHERE (c.active OR ?) AND c.id>? ORDER BY c.id LIMIT ?")?;
    let mut rows = q.query(params![admin, page.cursor, page.limit()?])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        out.push(json!({"id":r.get::<_,i64>(0)?,"kind":r.get::<_,String>(1)?,"name":r.get::<_,String>(2)?,
            "description":r.get::<_,String>(3)?,"asset_id":r.get::<_,i64>(4)?,"asset":serde_json::from_str::<Value>(&r.get::<_,String>(5)?)?,
            "style":serde_json::from_str::<Value>(&r.get::<_,String>(6)?)?,"sort_order":r.get::<_,i32>(7)?,
            "active":r.get::<_,bool>(8)?,"revision":r.get::<_,i64>(9)?}));
    }
    Ok(json!({"items":out}))
}
fn update(
    db: &Connection,
    now: i64,
    actor: i64,
    user: i64,
    kind: &str,
    payload: Value,
) -> Result<()> {
    db.prepare_cached("UPDATE accounts SET profile_revision=profile_revision+1 WHERE id=?")?
        .execute([user])?;
    events::record(db, now, Some(actor), kind, user, Some(user), payload)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub cosmetic_id: i64,
    pub expires_at: Option<i64>,
}
pub mod groups;

pub fn grant(db: &Connection, now: i64, actor: &Actor, user: i64, i: Grant) -> Result<Value> {
    actor.require(P::COSMETICS_GRANT)?;
    if i.expires_at.is_some_and(|v| v <= now) {
        return Err(Error::bad("invalid_expiry"));
    }
    if !db.prepare("SELECT 1 FROM accounts,cosmetics WHERE accounts.id=? AND NOT disabled AND cosmetics.id=? AND active")?
        .exists(params![user,i.cosmetic_id])?{return Err(Error::NOT_FOUND)}
    let id = issue(db, now, actor.id, user, &i, None)?;
    Ok(json!({"id":id}))
}
fn issue(
    db: &Connection,
    now: i64,
    actor: i64,
    user: i64,
    i: &Grant,
    reference: Option<&str>,
) -> Result<i64> {
    db.prepare_cached("INSERT INTO cosmetic_grants(account,cosmetic,source,actor,granted_at,expires_at,reference) VALUES(?,?,'admin',?,?,?,?)")?
        .execute(params![user,i.cosmetic_id,actor,now,i.expires_at,reference])?;
    let id = db.last_insert_rowid();
    update(
        db,
        now,
        actor,
        user,
        "cosmetics.granted",
        json!({"grant_id":id,"cosmetic_id":i.cosmetic_id}),
    )?;
    Ok(id)
}
pub fn revoke(db: &Connection, now: i64, actor: &Actor, id: i64) -> Result<Value> {
    actor.require(P::COSMETICS_GRANT)?;
    if db.prepare_cached("SELECT 1 FROM cosmetic_grants WHERE id=? AND source='admin' AND reference GLOB 'role:*' AND revoked_at IS NULL")?.exists([id])? {
        return Err(Error::conflict("role_bound_grant"));
    }
    withdraw(db, now, actor.id, id)?;
    Ok(json!({"ok":true}))
}

// Keep the equipped item and position if another independent grant
// still covers it. Never transfer an entitlement to a different account.
fn replace_worn(db: &Connection, now: i64, user: i64, id: i64) -> Result<bool> {
    let Some(item) = db
        .prepare_cached("SELECT cosmetic FROM equipped_cosmetics WHERE account=? AND grant_id=?")?
        .query_row(params![user, id], |row| row.get::<_, i64>(0))
        .optional()?
    else {
        return Ok(false);
    };
    let replacement = db.prepare_cached("SELECT id FROM cosmetic_grants WHERE account=? AND cosmetic=? AND revoked_at IS NULL
        AND (expires_at IS NULL OR expires_at>?) AND id<>? ORDER BY expires_at IS NULL DESC,expires_at DESC,id LIMIT 1")?
        .query_row(params![user,item,now,id], |r| r.get::<_,i64>(0)).optional()?;
    if let Some(other) = replacement {
        db.prepare_cached(
            "UPDATE equipped_cosmetics SET grant_id=? WHERE account=? AND grant_id=?",
        )?
        .execute(params![other, user, id])?;
    } else {
        db.prepare_cached("DELETE FROM equipped_cosmetics WHERE account=? AND grant_id=?")?
            .execute(params![user, id])?;
    }
    Ok(true)
}
fn withdraw(db: &Connection, now: i64, actor: i64, id: i64) -> Result<()> {
    let user=db.prepare_cached("UPDATE cosmetic_grants SET revoked_at=? WHERE id=? AND revoked_at IS NULL RETURNING account")?.query_row(params![now,id],|r|r.get(0))?;
    let worn = replace_worn(db, now, user, id)?;
    update(
        db,
        now,
        actor,
        user,
        "cosmetics.revoked",
        json!({"grant_id":id}),
    )?;
    if worn {
        events::appearance(db, now, user)?;
    }
    Ok(())
}

/// Reads enforce expiry immediately. Cleanup removes stale slots and records
/// exactly one durable invalidation per affected user in a bounded transaction.
pub(crate) fn expire(db: &Connection, now: i64) -> Result<()> {
    let mut affected = BTreeMap::<i64, Vec<i64>>::new();
    let mut worn = BTreeSet::new();
    let mut stmt = db.prepare(
        "UPDATE cosmetic_grants SET expiry_notified_at=?1
        WHERE id IN (SELECT id FROM cosmetic_grants WHERE expires_at<=?1
        AND revoked_at IS NULL AND expiry_notified_at IS NULL ORDER BY expires_at LIMIT 256)
        RETURNING account,id",
    )?;
    let mut rows = stmt.query([now])?;
    while let Some(row) = rows.next()? {
        let grant = row.get::<_, i64>(1)?;
        let user = row.get(0)?;
        affected.entry(user).or_default().push(grant);
        if replace_worn(db, now, user, grant)? {
            worn.insert(user);
        }
    }
    for (user, grants) in affected {
        db.execute(
            "UPDATE accounts SET profile_revision=profile_revision+1 WHERE id=?",
            [user],
        )?;
        events::record(
            db,
            now,
            None,
            "cosmetics.expired",
            user,
            Some(user),
            json!({"grant_ids":grants}),
        )?;
        if worn.contains(&user) {
            events::appearance(db, now, user)?;
        }
    }
    Ok(())
}
pub fn inventory(db: &Connection, now: i64, user: i64, page: &Page) -> Result<Value> {
    let mut q=db.prepare("SELECT g.id,g.cosmetic,g.source,g.granted_at,g.expires_at,c.kind,c.name,c.asset_id,c.revision,a.descriptor='null',
        g.source='admin' AND coalesce(g.reference GLOB 'role:*',0),
        json_extract(c.style,'$.text'),coalesce(json_extract(c.style,'$.text_color'),json_extract(c.style,'$.color')),
        json_extract(c.style,'$.background_color')
        FROM cosmetic_grants g JOIN cosmetics c ON g.cosmetic=c.id JOIN assets a ON a.id=c.asset_id
        WHERE g.account=? AND g.revoked_at IS NULL
        AND (g.expires_at IS NULL OR g.expires_at>?) AND c.active AND g.id>? ORDER BY g.id LIMIT ?")?;
    let grants=q.query_map(params![user,now,page.cursor,page.limit()?],|r|{
        let mut grant = json!({"grant_id":r.get::<_,i64>(0)?,
        "cosmetic_id":r.get::<_,i64>(1)?,"source":r.get::<_,String>(2)?,"granted_at":r.get::<_,i64>(3)?,
        "expires_at":r.get::<_,Option<i64>>(4)?,"kind":r.get::<_,String>(5)?,"name":r.get::<_,String>(6)?,
        "asset_id":r.get::<_,i64>(7)?,"revision":r.get::<_,i64>(8)?,"text_only":r.get::<_,bool>(9)?,"role_bound":r.get::<_,bool>(10)?});
        if grant["kind"] == "profile_background" {
            grant["color"] = json!(r.get::<_,Option<String>>(12)?);
        }
        if grant["kind"] == "title" {
            let text = r.get::<_,Option<String>>(11)?;
            grant["image_only"] = json!(text.is_none());
            grant["label"] = text.map(Value::String).unwrap_or_else(||grant["name"].clone());
            grant["color"] = json!(r.get::<_,Option<String>>(12)?);
            grant["background_color"] = json!(r.get::<_,Option<String>>(13)?);
        }
        Ok(grant)
    })?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"grants":grants,"equipment":equipment(db,user,now)?}))
}
pub fn equipment(db: &Connection, user: i64, now: i64) -> Result<Value> {
    let private = loadout(db, user, now, |r| {
        let mut item = json!(reference(r)?);
        item["grant_id"] = json!(r.get::<_, i64>(4)?);
        item["expires_at"] = json!(r.get::<_, Option<i64>>(5)?);
        Ok(item)
    })?;
    Ok(json!(private))
}

/// A public card can be sent to the UI before an asset is cached.
pub fn public_equipment(db: &Connection, user: i64, now: i64) -> Result<rble_protocol::Equipment> {
    loadout(db, user, now, reference)
}

/// Resolve only already-visible accounts in one lookup. The selected personal
/// avatar is a fallback, never a second visible face underneath worn art.
pub(crate) fn portraits(
    db: &Connection,
    now: i64,
    accounts: impl Iterator<Item = i64>,
) -> Result<BTreeMap<i64, rble_protocol::chat::Portrait>> {
    let ids: BTreeSet<_> = accounts.collect();
    let mut portraits = BTreeMap::<i64, rble_protocol::chat::Portrait>::new();
    if ids.is_empty() {
        return Ok(portraits);
    }
    let mut stmt = db.prepare_cached(
        "WITH visible(account) AS (SELECT value FROM json_each(?1))
         SELECT p.account,NULL,NULL,p.asset_id,NULL FROM visible v
         JOIN personal_avatars p ON p.account=v.account AND p.selected=1
         JOIN accounts a ON a.id=p.account AND NOT a.disabled
         UNION ALL
         SELECT e.account,e.kind,e.cosmetic,c.asset_id,c.revision FROM visible v
         JOIN equipped_cosmetics e ON e.account=v.account AND e.kind IN ('avatar','avatar_frame')
         JOIN accounts a ON a.id=e.account AND NOT a.disabled
         JOIN cosmetic_grants g ON g.id=e.grant_id AND g.account=e.account
         JOIN cosmetics c ON c.id=e.cosmetic AND c.active
         WHERE g.revoked_at IS NULL AND (g.expires_at IS NULL OR g.expires_at>?2)",
    )?;
    let mut rows = stmt.query(params![serde_json::to_string(&ids)?, now])?;
    while let Some(r) = rows.next()? {
        let portrait = portraits.entry(r.get(0)?).or_default();
        let asset_id = r.get(3)?;
        if let Some(kind) = r.get::<_, Option<String>>(1)? {
            if kind == "avatar" {
                portrait.avatar_asset_id = Some(asset_id);
            }
            portrait.equipment.insert(
                kind,
                vec![rble_protocol::CosmeticRef {
                    id: r.get(2)?,
                    asset_id,
                    revision: r.get(4)?,
                    ..Default::default()
                }],
            );
        } else {
            portrait.avatar_asset_id.get_or_insert(asset_id);
        }
    }
    Ok(portraits)
}

fn reference(r: &rusqlite::Row<'_>) -> rusqlite::Result<rble_protocol::CosmeticRef> {
    Ok(rble_protocol::CosmeticRef {
        id: r.get(1)?,
        asset_id: r.get(2)?,
        revision: r.get(3)?,
        label: r.get(6)?,
        text_only: r.get(7)?,
        color: r.get(8)?,
        image_only: r.get(9)?,
        background_color: r.get(10)?,
    })
}

fn loadout<T>(
    db: &Connection,
    user: i64,
    now: i64,
    project: impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<BTreeMap<String, Vec<T>>> {
    let mut q = db.prepare_cached(
        "SELECT e.kind, e.cosmetic, c.asset_id, c.revision, e.grant_id, g.expires_at,
         CASE WHEN c.kind='title' THEN coalesce(json_extract(c.style,'$.text'),c.name)
              WHEN c.kind='badge' THEN c.name END,
         a.descriptor='null',
         CASE WHEN c.kind IN ('title','profile_background') THEN coalesce(json_extract(c.style,'$.text_color'),json_extract(c.style,'$.color')) END,
         c.kind='title' AND json_extract(c.style,'$.text') IS NULL,
         CASE WHEN c.kind='title' THEN json_extract(c.style,'$.background_color') END
         FROM equipped_cosmetics e
         JOIN cosmetic_grants g ON g.id=e.grant_id JOIN cosmetics c ON c.id=e.cosmetic
         JOIN assets a ON a.id=c.asset_id
         WHERE e.account=?1 AND c.active AND g.revoked_at IS NULL
         AND (g.expires_at IS NULL OR g.expires_at>?2) ORDER BY e.kind,e.position",
    )?;
    let mut rows = q.query(params![user, now])?;
    let mut result = BTreeMap::<String, Vec<T>>::new();
    while let Some(row) = rows.next()? {
        result.entry(row.get(0)?).or_default().push(project(row)?);
    }
    Ok(result)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Loadout {
    pub grant_ids: Vec<i64>,
}
pub fn equip(db: &Connection, now: i64, actor: &Actor, i: Loadout) -> Result<Value> {
    check(i.grant_ids.len() <= 16 + 16 + 5)?;
    let mut used = BTreeSet::new();
    let mut positions = BTreeMap::<String, i64>::new();
    let previous = public_equipment(db, actor.id, now)?;
    db.execute("DELETE FROM equipped_cosmetics WHERE account=?", [actor.id])?;
    for grant in i.grant_ids {
        let (item,kind):(i64,String)=db.query_row("SELECT g.cosmetic,c.kind FROM cosmetic_grants g JOIN cosmetics c ON c.id=g.cosmetic
            WHERE g.id=? AND g.account=? AND c.active AND g.revoked_at IS NULL AND (g.expires_at IS NULL OR g.expires_at>?)",
            params![grant,actor.id,now],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.ok_or(Error::FORBIDDEN)?;
        let position = positions.entry(kind.clone()).or_default();
        let limit = if matches!(kind.as_str(), "badge" | "title") {
            16
        } else {
            1
        };
        if !used.insert(item) || *position >= limit {
            return Err(Error::conflict("slot_conflict"));
        }
        db.execute(
            "INSERT INTO equipped_cosmetics VALUES(?,?,?,?,?)",
            params![actor.id, kind, *position, item, grant],
        )?;
        *position += 1;
    }
    update(db, now, actor.id, actor.id, "cosmetics.equipped", json!({}))?;
    if previous != public_equipment(db, actor.id, now)? {
        events::appearance(db, now, actor.id)?;
    }
    Ok(json!({"equipment":equipment(db,actor.id,now)?}))
}
