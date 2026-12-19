use crate::{
    Error, Result, Service, events,
    policy::{self, Actor},
    security::{digest, random_key, username, valid_code, valid_text},
    users,
};
use rand::Rng;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Device {
    pub device_id: String,
    pub platform: String,
    pub app_version: String,
    pub icon_pack_version: u32,
}
impl Device {
    fn validate(mut self) -> Result<Self> {
        if self.device_id.is_empty() {
            self.device_id = random_key()
        }
        if self.platform.is_empty() {
            self.platform = "unknown".into()
        }
        if self.device_id.len() > 96
            || !self
                .device_id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            || !rble_protocol::DEVICE_PLATFORMS.contains(&self.platform.as_str())
            || !valid_text(&self.app_version, 48)
        {
            return Err(Error::bad("invalid_device"));
        }
        Ok(self)
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Register {
    username: String,
    password: String,
    #[serde(alias = "inviteCode")]
    invite_code: String,
    #[serde(default)]
    device: Device,
    #[serde(default)]
    remember: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
    username: String,
    password: String,
    #[serde(default)]
    pub(crate) admin_console: bool,
    #[serde(default)]
    device: Device,
    #[serde(default)]
    remember: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    #[serde(alias = "currentPassword")]
    current_password: String,
    #[serde(alias = "newPassword")]
    new_password: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reset {
    #[serde(alias = "resetCode")]
    reset_code: String,
    #[serde(alias = "newPassword")]
    new_password: String,
}

pub(crate) fn session(db: &Connection, now: i64, hash: &str) -> Result<(i64, String)> {
    db.prepare_cached(
        "SELECT a.id,s.id FROM sessions s JOIN accounts a ON s.account=a.id WHERE s.digest=? AND
        s.revoked_at IS NULL AND s.expires_at>? AND s.revision=a.auth_revision AND NOT a.disabled",
    )?
    .query_row(params![hash, now], |r| Ok((r.get(0)?, r.get(1)?)))
    .optional()?
    .ok_or(Error::UNAUTHORIZED)
}

pub fn authenticate(db: &Connection, now: i64, hash: &str) -> Result<Actor> {
    let (id, sid) = session(db, now, hash)?;
    policy::resolve(db, id, sid, &[])
}

pub(crate) fn member(db: &Connection, now: i64, hash: &str, unmetered: bool) -> Result<Actor> {
    let mut actor = authenticate(db, now, hash)?;
    actor.unmetered = unmetered;
    Ok(actor)
}
fn invite(db: &Connection, now: i64, hash: &str) -> Result<(i64, bool)> {
    db.query_row("SELECT id,source='bootstrap' FROM invites WHERE digest=? AND used<max_uses AND revoked_at IS NULL
        AND (expires_at IS NULL OR expires_at>?)",params![hash,now],|r|Ok((r.get(0)?,r.get(1)?)))
        .optional()?.ok_or(Error::bad("invalid_invite"))
}
fn access_lifetime(actor: &Actor) -> i64 {
    if actor.owner || actor.priority > 0 {
        3600
    } else {
        86400
    }
}

fn issue(db: &Connection, id: i64, device: Device, now: i64, remember: bool) -> Result<Value> {
    let rev: i64 = db.query_row(
        "SELECT auth_revision FROM accounts WHERE id=? AND disabled=0",
        [id],
        |r| r.get(0),
    )?;
    db.execute("INSERT INTO devices(account,device_id,platform,app_version,icon_pack_version,last_seen) VALUES(?,?,?,?,?,?)
        ON CONFLICT(account,device_id) DO UPDATE SET platform=excluded.platform,app_version=excluded.app_version,
        icon_pack_version=excluded.icon_pack_version,last_seen=excluded.last_seen",
        params![id,device.device_id,device.platform,device.app_version,device.icon_pack_version,now])?;
    db.execute(
        "UPDATE sessions SET revoked_at=? WHERE account=? AND revoked_at IS NULL AND
        (device_id=? OR coalesce(resume_until,expires_at)<=?)",
        params![now, id, device.device_id, now],
    )?;
    // Keep the live voice device when enforcing the eight-session limit.
    // Explicit revocation and same-device sign-in still disconnect it.
    db.execute(
        "UPDATE sessions SET revoked_at=?1 WHERE id IN
        (SELECT s.id FROM sessions s JOIN devices d USING(account,device_id)
        WHERE s.account=?2 AND s.revoked_at IS NULL
        ORDER BY EXISTS(SELECT 1 FROM voice_sessions v WHERE v.account=?2
            AND v.parent_session=s.id AND v.last_seen>?1-10) DESC,
            (d.platform='web_admin'),s.rowid DESC LIMIT -1 OFFSET 7)",
        params![now, id],
    )?;
    let (sid, token) = (random_key(), random_key());
    let actor = policy::resolve(db, id, sid.clone(), &[])?;
    let ttl = access_lifetime(&actor);
    let resume = remember.then(random_key);
    let deadline = remember.then_some(
        now + 86400
            * if actor.owner || actor.priority > 0 {
                7
            } else {
                30
            },
    );
    db.execute("INSERT INTO sessions(id,digest,account,device_id,revision,created_at,expires_at,resume_digest,resume_until)
        VALUES(?,?,?,?,?,?,?,?,?)",params![sid,digest(&token),id,device.device_id,rev,now,now+ttl,resume.as_deref().map(digest),deadline])?;
    db.execute(
        "UPDATE accounts SET last_login=? WHERE id=?",
        params![now, id],
    )?;
    events::record(
        db,
        now,
        Some(id),
        "session.created",
        id,
        Some(id),
        json!({}),
    )?;
    Ok(
        json!({"token":token,"expires_at":now+ttl,"expiresAt":now+ttl,"session_id":sid,
        "device_id":device.device_id,"user":users::profile(db,now,&actor)?,"resume_token":resume,"resume_until":deadline}),
    )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resume {
    device: Device,
    /// Optional proof of an active connection. Renew it in place to avoid
    /// interrupting live voice and authenticated WebSockets.
    active_token: Option<String>,
}

pub fn resume(
    db: &Connection,
    now: i64,
    hash: &str,
    request: Resume,
    peer: crate::geo::Access,
) -> Result<Value> {
    let device = request.device.validate()?;
    let (id,sid,until,access,expiry):(i64,String,i64,String,i64)=db.query_row(
        "SELECT a.id,s.id,s.resume_until,s.digest,s.expires_at FROM sessions s JOIN accounts a ON s.account=a.id
        JOIN devices d ON d.account=s.account AND d.device_id=s.device_id
        WHERE s.resume_digest=? AND s.resume_until>? AND s.revoked_at IS NULL AND NOT a.disabled
        AND s.revision=a.auth_revision AND d.device_id=? AND d.platform=?",
        params![hash,now,device.device_id,device.platform],
        |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?.ok_or(Error::UNAUTHORIZED)?;
    let actor = policy::resolve(db, id, sid.clone(), &[])?;
    let token = match request.active_token {
        Some(token) if expiry > now && digest(&token) == access => token,
        Some(_) => return Err(Error::UNAUTHORIZED),
        None => {
            peer.record(db, now, id, Some(&device.device_id))?;
            db.execute("DELETE FROM ws_tickets WHERE session_id=?", [&sid])?;
            db.execute("DELETE FROM voice_tickets WHERE session_id=?", [&sid])?;
            // A previous process using this same device may still be in its
            // grace period. Only the newly authenticated process may rejoin.
            crate::voice::finish_device(db, now, &sid)?;
            random_key()
        }
    };
    let expires = (now + access_lifetime(&actor)).min(until);
    let rotated = random_key();
    db.execute(
        "UPDATE sessions SET digest=?,expires_at=?,resume_digest=? WHERE id=?",
        params![digest(&token), expires, digest(&rotated), sid],
    )?;
    db.execute("UPDATE devices SET last_seen=?,app_version=?,icon_pack_version=? WHERE account=? AND device_id=?",
        params![now,device.app_version,device.icon_pack_version,id,device.device_id])?;
    events::record(
        db,
        now,
        Some(id),
        "session.resumed",
        id,
        Some(id),
        json!({}),
    )?;
    Ok(
        json!({"token":token,"expires_at":expires,"expiresAt":expires,"session_id":sid,"device_id":device.device_id,
        "user":users::profile(db,now,&actor)?,"resume_token":rotated,"resume_until":until}),
    )
}

pub fn invalidate(db: &Connection, id: i64, now: i64) -> Result<()> {
    db.execute(
        "UPDATE accounts SET auth_revision=auth_revision+1 WHERE id=?",
        [id],
    )?;
    db.execute(
        "UPDATE sessions SET revoked_at=? WHERE account=? AND revoked_at IS NULL",
        params![now, id],
    )?;
    db.execute("DELETE FROM password_resets WHERE account=?", [id])?;
    Ok(())
}
pub fn revoke(db: &Connection, now: i64, actor: &Actor, session: &str) -> Result<Value> {
    if db.execute(
        "UPDATE sessions SET revoked_at=? WHERE account=? AND id=? AND revoked_at IS NULL",
        params![now, actor.id, session],
    )? == 0
    {
        return Err(Error::NOT_FOUND);
    }
    events::record(
        db,
        now,
        Some(actor.id),
        "session.revoked",
        actor.id,
        Some(actor.id),
        json!({"session_id":session}),
    )?;
    Ok(json!({"ok":true}))
}
pub fn sessions(db: &Connection, now: i64, actor: &Actor) -> Result<Value> {
    let mut q=db.prepare("SELECT s.id,d.device_id,d.platform,d.app_version,d.icon_pack_version,s.created_at,coalesce(s.resume_until,s.expires_at)
        FROM sessions s JOIN devices d USING(account,device_id)
        WHERE account=? AND revoked_at IS NULL AND coalesce(resume_until,expires_at)>? ORDER BY s.created_at DESC,s.rowid DESC")?;
    let list=q.query_map(params![actor.id,now],|r|Ok(json!({"id":r.get::<_,String>(0)?,"device_id":r.get::<_,String>(1)?,
        "platform":r.get::<_,String>(2)?,"app_version":r.get::<_,String>(3)?,"icon_pack_version":r.get::<_,u32>(4)?,
        "created_at":r.get::<_,i64>(5)?,"expires_at":r.get::<_,i64>(6)?,"current":r.get::<_,String>(0)?==actor.session})))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"sessions":list}))
}

impl Service {
    pub(crate) async fn register(
        &self,
        input: Register,
        access: crate::geo::Access,
    ) -> Result<Value> {
        let login = username(&input.username)?;
        let device = input.device.validate()?;
        valid_code(&input.invite_code)?;
        let hash = digest(&input.invite_code);
        let check = hash.clone();
        self.read(move |db, now| invite(db, now, &check)).await?;
        let phc = self.passwords.hash(input.password).await?;
        let (result, admin) = self
            .write(move |db, now| {
                let (code, admin) = invite(db, now, &hash)?;
                if admin
                    && db
                        .prepare("SELECT 1 FROM user_roles r JOIN accounts a ON a.id=r.account WHERE role=2 AND NOT a.disabled")?
                        .exists([])?
                {
                    return Err(Error::bad("invalid_invite"));
                }
                if db
                    .prepare("SELECT 1 FROM accounts WHERE login=?")?
                    .exists([&login])?
                {
                    return Err(Error::conflict("name_taken"));
                }
                let mut rng = rand::thread_rng();
                let mut id = 0;
                for _ in 0..16 {
                    let candidate: i64 = rng.gen_range(1_000_000_000..2_000_000_000);
                    if !db
                        .prepare("SELECT 1 FROM accounts WHERE id=?")?
                        .exists([candidate])?
                    {
                        id = candidate;
                        break;
                    }
                }
                if id == 0 {
                    return Err(Error::BUSY);
                }
                db.execute(
                    "INSERT INTO accounts(id,username,login,nickname,created_at) VALUES(?,?,?,?,?)",
                    params![id, input.username, login, input.username, now],
                )?;
                db.execute(
                    "INSERT INTO credentials(account,phc) VALUES(?,?)",
                    params![id, phc],
                )?;
                if admin {
                    db.execute("INSERT INTO user_roles VALUES(?,2)", [id])?;
                    db.execute(
                        "UPDATE invites SET revoked_at=? WHERE source='bootstrap'",
                        [now],
                    )?;
                }
                db.execute("UPDATE invites SET used=used+1 WHERE id=?", [code])?;
                db.execute(
                    "INSERT INTO invite_uses VALUES(?,?,?)",
                    params![id, code, now],
                )?;
                events::record(
                    db,
                    now,
                    Some(id),
                    "account.registered",
                    id,
                    Some(id),
                    json!({"bootstrap":admin}),
                )?;
                access.record(db, now, id, Some(&device.device_id))?;
                Ok((issue(db, id, device, now, input.remember)?, admin))
            })
            .await?;
        if admin {
            let _ = std::fs::remove_file(self.bootstrap.as_ref());
        }
        Ok(result)
    }

    /// Password work is bounded and never holds the registry write lock.
    pub(crate) async fn verify_login(&self, name: String, password: String) -> Result<(i64, i64)> {
        let login = username(&name).ok();
        // Share a case-insensitive account budget across HTTPS and the Unix
        // voice bridge, even when requests arrive from different peers.
        self.passwords
            .attempts
            .take(digest(login.as_deref().unwrap_or_default()), 12)?;
        let row:Option<(i64,i64,Option<String>,bool)>=self.read(move|db,_|{
            Ok(db.query_row("SELECT a.id,a.auth_revision,c.phc,a.disabled FROM accounts a JOIN credentials c ON c.account=a.id
                WHERE a.login=?",[login],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?)
        }).await?;
        let (id, rev, phc, disabled) = row.unwrap_or((0, 0, None, true));
        self.passwords.verify(password, phc).await?;
        if disabled {
            return Err(Error::LOGIN);
        }
        Ok((id, rev))
    }
    pub(crate) async fn login(&self, input: Login, access: crate::geo::Access) -> Result<Value> {
        let mut device = input.device.validate()?;
        if input.admin_console {
            if input.remember {
                return Err(Error::bad("console_requires_ephemeral_session"));
            }
            // A console login must never replace a native device's session.
            device = Device {
                device_id: random_key(),
                platform: "web_admin".into(),
                ..Device::default()
            };
        }
        let (id, revision) = self.verify_login(input.username, input.password).await?;
        self.write(move |db, now| {
            if !db
                .prepare("SELECT 1 FROM accounts WHERE id=? AND auth_revision=? AND disabled=0")?
                .exists(params![id, revision])?
            {
                return Err(Error::LOGIN);
            }
            if input.admin_console && !policy::resolve(db, id, String::new(), &[])?.can_administer()
            {
                return Err(Error::FORBIDDEN);
            }
            access.record(db, now, id, Some(&device.device_id))?;
            issue(db, id, device, now, input.remember)
        })
        .await
    }
    pub(crate) async fn change(&self, hash: String, input: Change) -> Result<Value> {
        let check = hash.clone();
        let phc = self
            .read(move |db, now| {
                let actor = authenticate(db, now, &check)?;
                Ok(db.query_row(
                    "SELECT phc FROM credentials WHERE account=?",
                    [actor.id],
                    |r| r.get(0),
                )?)
            })
            .await?;
        self.passwords.verify(input.current_password, phc).await?;
        let new = self.passwords.hash(input.new_password).await?;
        self.write(move |db, now| {
            let actor = authenticate(db, now, &hash)?;
            let device = db.query_row(
                "SELECT d.device_id,d.platform,d.app_version,d.icon_pack_version
                FROM devices d JOIN sessions s USING(account,device_id) WHERE s.id=?",
                [actor.session],
                |r| {
                    Ok(Device {
                        device_id: r.get(0)?,
                        platform: r.get(1)?,
                        app_version: r.get(2)?,
                        icon_pack_version: r.get(3)?,
                    })
                },
            )?;
            invalidate(db, actor.id, now)?;
            db.execute(
                "UPDATE credentials SET phc=? WHERE account=?",
                params![new, actor.id],
            )?;
            events::record(
                db,
                now,
                Some(actor.id),
                "account.password_changed",
                actor.id,
                Some(actor.id),
                json!({}),
            )?;
            issue(db, actor.id, device, now, false)
        })
        .await
    }
    pub(crate) async fn reset(&self, input: Reset) -> Result<Value> {
        fn find(db: &Connection, hash: &str, now: i64) -> Result<i64> {
            db.query_row(
                "SELECT account FROM password_resets r JOIN accounts a ON a.id=r.account
                WHERE r.digest=? AND r.expires_at>? AND NOT a.disabled",
                params![hash, now],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::bad("bad_reset"))
        }
        let hash = digest(input.reset_code);
        let check = hash.clone();
        self.read(move |db, now| find(db, &check, now)).await?;
        let new = self.passwords.hash(input.new_password).await?;
        self.write(move |db, now| {
            let id = find(db, &hash, now)?;
            invalidate(db, id, now)?;
            db.execute(
                "UPDATE credentials SET phc=? WHERE account=?",
                params![new, id],
            )?;
            events::record(
                db,
                now,
                Some(id),
                "account.password_reset",
                id,
                Some(id),
                json!({}),
            )?;
            Ok(json!({"ok":true}))
        })
        .await
    }
}
