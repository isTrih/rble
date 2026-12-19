//! Apply a bounded command buffer using ordinary policy and domain services.
//! For member writes the recipient comes from the event, never guest input.
use super::{
    Capability as C, Post, Principal,
    plugins::{self, Manifest},
};
use crate::{Error, Result, cosmetics, events, policy, users};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Command {
    Kv {
        key: String,
        value: Value,
    },
    Reward {
        xp: u32,
        level: Option<u32>,
    },
    Metadata {
        value: Value,
    },
    Role {
        id: i64,
        grant: bool,
    },
    Cosmetic {
        id: i64,
        grant: bool,
        seconds: Option<u32>,
    },
    Send {
        post: Post,
    },
}
const BAD: Error = Error::bad("plugin_command");
fn target(db: &Connection, p: &Principal, member: Option<i64>) -> Result<i64> {
    let id = member.ok_or(BAD)?;
    p.sponsor.manage(db, id)?;
    if !db
        .prepare_cached(
            "SELECT 1 FROM accounts a WHERE id=? AND NOT disabled AND
        NOT EXISTS(SELECT 1 FROM user_roles WHERE account=a.id AND role=2)",
        )?
        .exists([id])?
    {
        return Err(Error::FORBIDDEN);
    }
    Ok(id)
}
fn namespace(id: i64) -> String {
    format!("plugin_{id}")
}

pub(super) fn context(db: &Connection, p: &Principal, member: Option<i64>) -> Result<Value> {
    let mut input = json!({});
    if p.scope.has(C::KeyValue) {
        let kv: String =
            db.query_row("SELECT state FROM plugins WHERE id=?", [p.id], |r| r.get(0))?;
        input["kv"] = serde_json::from_str(&kv)?;
    }
    if (p.scope.has(C::Metadata) || p.scope.has(C::Profile))
        && p.sponsor
            .permissions
            .contains(crate::Permissions::USERS_MANAGE)
        && let Some(id) = member
        && target(db, p, member).is_ok()
    {
        let (level, xp, data): (i64, i64, String) = db.query_row(
            "SELECT level,xp,metadata FROM accounts WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if p.scope.has(C::Profile) {
            input["profile"] = json!({"level":level,"xp":xp});
        }
        if p.scope.has(C::Metadata) {
            input["metadata"] = serde_json::from_str::<Value>(&data)?[namespace(p.id)].clone();
        }
    }
    Ok(input)
}

fn reward_role(
    db: &Connection,
    t: i64,
    p: &Principal,
    member: i64,
    id: i64,
    grant: bool,
) -> Result<()> {
    plugins::check_role(db, &p.sponsor, id)?;
    if grant {
        if db
            .prepare_cached("SELECT 1 FROM user_roles WHERE account=? AND role=?")?
            .exists(params![member, id])?
        {
            return Ok(());
        }
        policy::set_role(db, t, &p.sponsor, member, id, true)?;
        db.execute(
            "INSERT INTO plugin_roles(plugin,account,role) VALUES(?,?,?)",
            params![p.id, member, id],
        )?;
    } else if db
        .prepare_cached("SELECT 1 FROM plugin_roles WHERE plugin=? AND account=? AND role=?")?
        .exists(params![p.id, member, id])?
    {
        policy::set_role(db, t, &p.sponsor, member, id, false)?;
    }
    Ok(())
}

fn cosmetic(
    db: &Connection,
    t: i64,
    p: &Principal,
    member: i64,
    id: i64,
    grant: bool,
    seconds: Option<u32>,
) -> Result<()> {
    let key = namespace(p.id);
    let previous:Option<i64>=db.query_row("SELECT id FROM cosmetic_grants WHERE account=? AND cosmetic=?
        AND source='plugin' AND reference=? AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at>?)",
        params![member,id,key,t],|r|r.get(0)).optional()?;
    match (grant, previous) {
        (true, None) => {
            if seconds.is_some_and(|s| !(1..=31_536_000).contains(&s)) {
                return Err(BAD);
            }
            let record = cosmetics::grant(
                db,
                t,
                &p.sponsor,
                member,
                cosmetics::Grant {
                    cosmetic_id: id,
                    expires_at: seconds.map(|s| t + i64::from(s)),
                },
            )?;
            db.execute(
                "UPDATE cosmetic_grants SET source='plugin',reference=? WHERE id=?",
                params![key, record["id"].as_i64().ok_or(Error::STORAGE)?],
            )?;
        }
        (false, Some(previous)) => {
            cosmetics::revoke(db, t, &p.sponsor, previous)?;
        }
        _ => {}
    }
    Ok(())
}

pub(super) async fn prepare(
    s: &crate::Service,
    p: &Principal,
    values: Vec<Value>,
) -> Result<Vec<Command>> {
    let mut result = Vec::with_capacity(values.len());
    for v in values {
        let command = serde_json::from_value::<Command>(v).map_err(|_| BAD)?;
        result.push(match command {
            Command::Send { post } => Command::Send {
                post: p.review(s, post).await?,
            },
            other => other,
        })
    }
    Ok(result)
}

pub(super) fn apply(
    db: &Connection,
    now: i64,
    p: &Principal,
    m: &Manifest,
    event: &Value,
    commands: Vec<Command>,
) -> Result<()> {
    if commands.is_empty() {
        return Ok(());
    }
    let before = events::latest(db)?;
    let subject = event["payload"]["member"].as_i64();
    let mut kv = None;
    for command in commands {
        match command {
            Command::Kv { key, value } => {
                p.scope.require(C::KeyValue)?;
                if key.is_empty()
                    || key.len() > 64
                    || !key
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
                    || value.to_string().len() > 4096
                {
                    return Err(BAD);
                }
                if kv.is_none() {
                    kv = Some(context(db, p, None)?["kv"].take());
                }
                let state = kv.as_mut().and_then(Value::as_object_mut).ok_or(BAD)?;
                if value.is_null() {
                    state.remove(&key);
                } else {
                    state.insert(key, value);
                }
            }
            Command::Reward { xp, level } => {
                p.scope.require(C::Profile)?;
                let user = target(db, p, subject)?;
                let prior: i64 =
                    db.query_row("SELECT xp FROM accounts WHERE id=?", [user], |r| r.get(0))?;
                if xp > 100000 {
                    return Err(BAD);
                }
                users::update_account(
                    db,
                    now,
                    &p.sponsor,
                    user,
                    users::AdminProfile {
                        level: level.map(i64::from),
                        xp: Some(prior.checked_add(xp.into()).ok_or(BAD)?),
                        metadata: None,
                    },
                )?;
            }
            Command::Metadata { value } => {
                p.scope.require(C::Metadata)?;
                let user = target(db, p, subject)?;
                let raw: String =
                    db.query_row("SELECT metadata FROM accounts WHERE id=?", [user], |r| {
                        r.get(0)
                    })?;
                let mut metadata: Value = serde_json::from_str(&raw)?;
                let object = metadata.as_object_mut().ok_or(BAD)?;
                if value.is_null() {
                    object.remove(&namespace(p.id));
                } else {
                    object.insert(namespace(p.id), value);
                }
                p.sponsor.require(crate::Permissions::USERS_MANAGE)?;
                db.execute(
                    "UPDATE accounts SET metadata=? WHERE id=?",
                    params![policy::metadata(&metadata)?, user],
                )?;
                super::audit(db, now, p.id, "plugin.metadata", user)?;
            }
            Command::Role { id, grant } => {
                p.scope.require(C::Roles)?;
                if !m.roles.contains(&id) {
                    return Err(Error::FORBIDDEN);
                }
                reward_role(db, now, p, target(db, p, subject)?, id, grant)?;
            }
            Command::Cosmetic { id, grant, seconds } => {
                p.scope.require(C::Cosmetics)?;
                if !m.cosmetics.contains(&id) {
                    return Err(Error::FORBIDDEN);
                }
                cosmetic(db, now, p, target(db, p, subject)?, id, grant, seconds)?;
            }
            Command::Send { post } => {
                p.post(db, now, post)?;
            }
        }
    }
    if let Some(state) = kv {
        let data = state.to_string();
        if data.len() > 16384 {
            return Err(BAD);
        }
        db.execute("UPDATE plugins SET state=? WHERE id=?", params![data, p.id])?;
    }
    super::audit(
        db,
        now,
        p.id,
        "plugin.applied",
        event["cursor"].as_i64().ok_or(BAD)?,
    )?;
    p.tag(db, before)
}
