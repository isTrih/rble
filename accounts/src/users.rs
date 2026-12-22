use crate::{
    Error, Result, auth, cosmetics, events,
    policy::{self, Actor, Permissions as P},
    security::{digest, random_key, valid_code, valid_text},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

pub fn profile(db: &Connection, now: i64, actor: &Actor) -> Result<Value> {
    let mut value=db.query_row("SELECT id,username,nickname,bio,level,xp,disabled,created_at,last_login,profile_revision,
        json_type(metadata,'$._rble_away') IS 'true'
        FROM accounts WHERE id=?",[actor.id],|r|Ok(json!({
        "id":r.get::<_,i64>(0)?,"username":r.get::<_,String>(1)?,"nickname":r.get::<_,String>(2)?,
        "bio":r.get::<_,String>(3)?,"level":r.get::<_,i64>(4)?,"xp":r.get::<_,i64>(5)?,"disabled":r.get::<_,bool>(6)?,
        "createdAt":r.get::<_,i64>(7)?,"lastLoginAt":r.get::<_,Option<i64>>(8)?,
        "profile_revision":r.get::<_,i64>(9)?,"away":r.get::<_,bool>(10)?,"role":if actor.owner{"admin"}else{"user"},
        "permissions":actor.permissions.bits().to_string()
    })))?;
    let roles=db.prepare("SELECT id FROM roles WHERE id=1 OR id IN (SELECT role FROM user_roles WHERE account=?) ORDER BY priority DESC,id")?
        .query_map([actor.id],|r|r.get::<_,i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    value["roles"] = json!(roles);
    value["equipment"] = cosmetics::equipment(db, actor.id, now)?;
    value["cover_asset_id"] = json!(crate::media::Slot::Cover.selected(db, actor.id)?);
    value["avatar_asset_id"] = json!(crate::media::avatar_id(
        db,
        actor.id,
        value["equipment"]["avatar"][0]["asset_id"].as_i64()
    )?);
    Ok(value)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileInput {
    nickname: Option<String>,
    bio: Option<String>,
    away: Option<bool>,
}
pub fn edit_profile(
    db: &Connection,
    now: i64,
    actor: &Actor,
    input: ProfileInput,
) -> Result<Value> {
    if input.nickname.is_none() && input.bio.is_none() && input.away.is_none()
        || input
            .nickname
            .as_ref()
            .is_some_and(|s| s.trim().is_empty() || !valid_text(s, 48))
        || input.bio.as_ref().is_some_and(|s| !valid_text(s, 512))
    {
        return Err(Error::bad("invalid_profile"));
    }
    let changed = db.query_row(
        "SELECT nickname IS NOT coalesce(?1,nickname) OR
         (?3 IS NOT NULL AND ?3 != (json_type(metadata,'$._rble_away') IS 'true'))
         FROM accounts WHERE id=?2",
        params![input.nickname, actor.id, input.away],
        |r| r.get::<_, bool>(0),
    )?;
    db.execute(
        "UPDATE accounts SET nickname=COALESCE(?,nickname),bio=COALESCE(?,bio),
        metadata=CASE ? WHEN 1 THEN json_set(metadata,'$._rble_away',json('true'))
                        WHEN 0 THEN json_remove(metadata,'$._rble_away') ELSE metadata END,
        profile_revision=profile_revision+1 WHERE id=?",
        params![input.nickname, input.bio, input.away, actor.id],
    )?;
    events::record(
        db,
        now,
        Some(actor.id),
        "profile.updated",
        actor.id,
        Some(actor.id),
        json!({}),
    )?;
    if changed {
        events::appearance(db, now, actor.id)?;
        // Invalidate only existing two-party inboxes. A private profile event
        // stays private and no DM is opened or marked read by a status change.
        if input.away.is_some() {
            let mut pairs = db.prepare_cached(
                "SELECT instance FROM direct_pairs d WHERE
                 (d.low=?1 OR d.high=?1) AND
                 (CASE WHEN d.low=?1 THEN d.opened_high ELSE d.opened_low END OR
                  EXISTS(SELECT 1 FROM messages m WHERE m.instance=d.instance))",
            )?;
            for pair in pairs.query_map([actor.id], |r| r.get::<_, String>(0))? {
                crate::directory::presence_changed(db, now, &pair?)?;
            }
        }
    }
    Ok(json!({"user":profile(db,now,actor)?}))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminProfile {
    pub(crate) level: Option<i64>,
    pub(crate) xp: Option<i64>,
    pub(crate) metadata: Option<Value>,
}
// Reserve a single account preference outside the admin/plugin metadata budget.
// Metadata replacement cannot forge or reset a member's own availability.
pub(crate) fn replace_metadata(db: &Connection, id: i64, input: &Value) -> Result<()> {
    if input.get("_rble_away").is_some() {
        return Err(Error::bad("invalid_metadata"));
    }
    db.execute(
        "UPDATE accounts SET metadata=CASE WHEN json_type(metadata,'$._rble_away') IS 'true'
         THEN json_set(?1,'$._rble_away',json('true')) ELSE ?1 END WHERE id=?2",
        params![policy::metadata(input)?, id],
    )?;
    Ok(())
}

pub fn update_account(
    db: &Connection,
    now: i64,
    actor: &Actor,
    id: i64,
    input: AdminProfile,
) -> Result<Value> {
    actor.require(P::USERS_MANAGE)?;
    actor.manage(db, id)?;
    if input.level.is_some_and(|n| !(0..=1_000_000).contains(&n))
        || input
            .xp
            .is_some_and(|n| !(0..=9_007_199_254_740_991).contains(&n))
    {
        return Err(Error::bad("invalid_level"));
    }
    if let Some(metadata) = &input.metadata {
        replace_metadata(db, id, metadata)?;
    }
    let changed = db.query_row(
        "SELECT level IS NOT coalesce(?1,level) FROM accounts WHERE id=?2",
        params![input.level, id],
        |r| r.get::<_, bool>(0),
    )?;
    db.execute("UPDATE accounts SET level=COALESCE(?,level),xp=COALESCE(?,xp),profile_revision=profile_revision+1 WHERE id=?",
        params![input.level,input.xp,id])?;
    events::record(
        db,
        now,
        Some(actor.id),
        if changed {
            "profile.level_changed"
        } else {
            "profile.updated"
        },
        id,
        Some(id),
        json!({"level":input.level,"xp":input.xp}),
    )?;
    if changed {
        events::appearance(db, now, id)?;
    }
    Ok(json!({"ok":true}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceMute {
    muted: bool,
}

pub fn voice_mute(
    db: &Connection,
    now: i64,
    actor: &Actor,
    id: i64,
    input: VoiceMute,
) -> Result<Value> {
    actor.require(P::USERS_MANAGE)?;
    actor.manage(db, id)?;
    if db
        .prepare_cached("SELECT 1 FROM user_roles WHERE account=? AND role=?")?
        .exists(params![id, policy::OWNER])?
    {
        return Err(Error::FORBIDDEN);
    }
    let changed = if input.muted {
        db.execute(
            "INSERT INTO voice_mutes(account,created_at) VALUES(?,?) ON CONFLICT DO NOTHING",
            params![id, now],
        )?
    } else {
        db.execute("DELETE FROM voice_mutes WHERE account=?", [id])?
    };
    if changed != 0 {
        events::record(
            db,
            now,
            Some(actor.id),
            if input.muted {
                "voice.muted"
            } else {
                "voice.unmuted"
            },
            id,
            Some(id),
            json!({"muted":input.muted}),
        )?;
        if let Some(channel) = db.query_row(
            "SELECT instance FROM voice_sessions WHERE account=? AND server=1 AND joined_at IS NOT NULL AND last_seen>?",
            params![id, now - 5], |r| r.get::<_, String>(0)
        ).optional()? {
            crate::directory::presence_changed(db, now, &channel)?;
        }
    }
    Ok(json!({"ok":true}))
}

pub fn manage(db: &Connection, now: i64, actor: &Actor, id: i64, action: &str) -> Result<Value> {
    if matches!(action, "promote" | "demote") {
        return policy::set_role(db, now, actor, id, policy::OWNER, action == "promote");
    }
    actor.require(P::USERS_MANAGE)?;
    actor.manage(db, id)?;
    let disabled: bool = db.query_row("SELECT disabled FROM accounts WHERE id=?", [id], |r| {
        r.get(0)
    })?;
    if disabled && action != "enable" {
        return Err(Error::conflict("disabled"));
    }
    let mut response = json!({"ok":true});
    auth::invalidate(db, id, now)?;
    let event = match action {
        "disable" | "enable" => {
            db.execute(
                "UPDATE accounts SET disabled=? WHERE id=?",
                params![action == "disable", id],
            )?;
            crate::directory::changed(db, now, Some(actor.id))?;
            if action == "disable" {
                "account.disabled"
            } else {
                crate::cosmetics::groups::sync_member(db, now, id)?;
                "account.enabled"
            }
        }
        "signout" => "session.revoked_all",
        "reset" => {
            let code = random_key();
            db.execute("UPDATE credentials SET phc=NULL WHERE account=?", [id])?;
            db.execute(
                "INSERT INTO password_resets VALUES(?,?,?)",
                params![id, digest(&code), now + 900],
            )?;
            response = json!({"resetCode":code,"expiresAt":now+900});
            "account.reset_requested"
        }
        _ => return Err(Error::NOT_FOUND),
    };
    events::record(db, now, Some(actor.id), event, id, Some(id), json!({}))?;
    Ok(response)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Invite {
    label: String,
    code: Option<String>,
    #[serde(alias = "maxUses")]
    max_uses: u32,
    hours: u32,
}
impl Default for Invite {
    fn default() -> Self {
        Self {
            label: String::new(),
            code: None,
            max_uses: 1,
            hours: 24,
        }
    }
}
pub fn create_invite(db: &Connection, now: i64, actor: &Actor, input: Invite) -> Result<Value> {
    actor.require(P::INVITES_MANAGE)?;
    let code = input.code.unwrap_or_else(random_key);
    valid_code(&code)?;
    if !valid_text(&input.label, 50)
        || !(1..=1000).contains(&input.max_uses)
        || !(1..=8760).contains(&input.hours)
    {
        return Err(Error::bad("invalid_invite"));
    }
    let expires = now + 3600 * i64::from(input.hours);
    if db.execute(
        "INSERT INTO invites(digest,label,source,creator,max_uses,expires_at,created_at)
        VALUES(?,?,'admin',?,?,?,?) ON CONFLICT(digest) DO NOTHING",
        params![
            digest(&code),
            input.label.trim(),
            actor.id,
            input.max_uses,
            expires,
            now
        ],
    )? == 0
    {
        return Err(Error::conflict("code_taken"));
    }
    let id = db.last_insert_rowid();
    events::record(
        db,
        now,
        Some(actor.id),
        "invite.created",
        id,
        None,
        json!({}),
    )?;
    Ok(json!({"id":id,"code":code,"maxUses":input.max_uses,"expiresAt":expires}))
}
pub fn revoke_invite(db: &Connection, now: i64, actor: &Actor, id: i64) -> Result<Value> {
    actor.require(P::INVITES_MANAGE)?;
    if db.execute(
        "UPDATE invites SET revoked_at=? WHERE id=? AND source<>'bootstrap' AND revoked_at IS NULL",
        params![now, id],
    )? == 0
    {
        return Err(Error::NOT_FOUND);
    }
    events::record(
        db,
        now,
        Some(actor.id),
        "invite.revoked",
        id,
        None,
        json!({}),
    )?;
    Ok(json!({"ok":true}))
}
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Page {
    pub q: String,
    pub cursor: i64,
    pub limit: Option<u32>,
}
impl Page {
    pub fn limit(&self) -> Result<u32> {
        let n = self.limit.unwrap_or(50);
        if !(1..=100).contains(&n) || self.cursor < 0 || !valid_text(&self.q, 64) {
            return Err(Error::bad("invalid_page"));
        }
        Ok(n)
    }
}
pub fn list_users(
    db: &Connection,
    now: i64,
    actor: &Actor,
    page: &Page,
    online: &HashMap<i64, usize>,
    presence: bool,
) -> Result<Value> {
    actor.require(P::MEMBERS_VIEW)?;
    let mut stmt=db.prepare("SELECT a.id,a.username,a.nickname,a.disabled,a.level,a.xp,a.created_at,a.last_login,json_remove(a.metadata,'$._rble_away'),
        EXISTS(SELECT 1 FROM voice_sessions v WHERE v.account=a.id AND v.joined_at IS NOT NULL AND v.last_seen>?),a.bio,
        EXISTS(SELECT 1 FROM voice_mutes WHERE account=a.id)
        FROM accounts a WHERE id>? AND NOT EXISTS(SELECT 1 FROM extensions WHERE id=a.id) AND (instr(login,?) OR instr(lower(nickname),?) OR CAST(id AS TEXT)=?)
        ORDER BY id LIMIT ?")?;
    let search = page.q.to_ascii_lowercase();
    let mut rows = stmt.query(params![
        now - 8,
        page.cursor,
        search,
        search,
        search,
        page.limit()?
    ])?;
    let mut list = Vec::new();
    let mut devices=db.prepare("SELECT d.device_id,d.platform,d.app_version,d.icon_pack_version,d.last_seen
        FROM devices d INNER JOIN sessions s USING(account,device_id) WHERE s.account=? AND s.revoked_at IS NULL AND coalesce(s.resume_until,s.expires_at)>?
        ORDER BY d.last_seen DESC LIMIT 8")?;
    let mut roles = db.prepare("SELECT role FROM user_roles WHERE account=? ORDER BY role")?;
    while let Some(r) = rows.next()? {
        let id: i64 = r.get(0)?;
        let mut u = json!({"id":id,"username":r.get::<_,String>(1)?,"nickname":r.get::<_,String>(2)?,
            "disabled":r.get::<_,bool>(3)?,"level":r.get::<_,i64>(4)?,"xp":r.get::<_,i64>(5)?,
            "createdAt":r.get::<_,i64>(6)?,"lastLoginAt":r.get::<_,Option<i64>>(7)?,
            "voice_online":presence.then_some(r.get::<_,bool>(9)?),"ws_online":online.contains_key(&id)});
        if actor
            .permissions
            .intersects(P::USERS_MANAGE | P::ROLES_MANAGE)
        {
            let target = policy::resolve(db, id, String::new(), &[])?;
            if actor.permissions.contains(P::ROLES_MANAGE) {
                u["can_assign_roles"] = json!(actor.can_manage(&target));
            }
            if actor.permissions.contains(P::USERS_MANAGE) {
                u["can_voice_mute"] = json!(!target.owner && actor.can_manage(&target));
            }
        }
        if actor.permissions.contains(P::USERS_MANAGE) {
            u["voice_muted"] = json!(r.get::<_, bool>(11)?);
            u["bio"] = json!(r.get::<_, String>(10)?);
            u["metadata"] = serde_json::from_str(&r.get::<_, String>(8)?)?;
            u["devices"]=Value::Array(devices.query_map(params![id,now],|d|Ok(json!({"device_id":d.get::<_,String>(0)?,
                "platform":d.get::<_,String>(1)?,"app_version":d.get::<_,String>(2)?,"icon_pack_version":d.get::<_,u32>(3)?,
                "last_seen":d.get::<_,i64>(4)?})))?.collect::<rusqlite::Result<Vec<_>>>()?);
        }
        if actor.permissions.contains(P::ROLES_MANAGE) {
            u["roles"] = json!(
                roles
                    .query_map([id], |r| r.get::<_, i64>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            );
        }
        list.push(u);
    }
    let portraits =
        crate::cosmetics::portraits(db, now, list.iter().filter_map(|u| u["id"].as_i64()))?;
    for user in &mut list {
        if let Some(portrait) = user["id"].as_i64().and_then(|id| portraits.get(&id)) {
            user["portrait"] = json!(portrait);
        }
    }
    Ok(json!({"users":list,"serverTime":now,"presence":presence}))
}
pub fn list_invites(db: &Connection, actor: &Actor, page: &Page) -> Result<Value> {
    actor.require(P::INVITES_MANAGE)?;
    let mut q=db.prepare("SELECT id,label,source,max_uses,used,expires_at,revoked_at IS NOT NULL,created_at FROM invites
        WHERE source<>'bootstrap' AND (?=0 OR id<?) ORDER BY id DESC LIMIT ?")?;
    let list=q.query_map(params![page.cursor,page.cursor,page.limit()?],|r|Ok(json!({"id":r.get::<_,i64>(0)?,
        "label":r.get::<_,String>(1)?,"source":r.get::<_,String>(2)?,"maxUses":r.get::<_,i64>(3)?,
        "used":r.get::<_,i64>(4)?,"expiresAt":r.get::<_,Option<i64>>(5)?,"revoked":r.get::<_,bool>(6)?,"createdAt":r.get::<_,i64>(7)?})))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"invites":list}))
}
pub fn audit(db: &Connection, actor: &Actor, page: &Page) -> Result<Value> {
    actor.require(P::AUDIT_READ)?;
    let mut q=db.prepare("SELECT id,at,actor,action,target,request_id,result FROM audit_log WHERE ?=0 OR id<? ORDER BY id DESC LIMIT ?")?;
    let list=q.query_map(params![page.cursor,page.cursor,page.limit()?],|r|Ok(json!({"id":r.get::<_,i64>(0)?,
        "at":r.get::<_,i64>(1)?,"actor":r.get::<_,Option<i64>>(2)?,"action":r.get::<_,String>(3)?,
        "target":r.get::<_,Option<i64>>(4)?,"request_id":r.get::<_,String>(5)?,"result":r.get::<_,String>(6)?})))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"audit":list}))
}
