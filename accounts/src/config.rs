//! Remote config is presentation data. The authenticated account and its
//! stored device select a result. No caller-supplied targeting on member GETs.
use crate::{Error, Permissions, Result, events, policy::Actor};
use rble_protocol::{
    config::{Icon, Resources, Settings, Snapshot},
    media::Upload,
};
use rusqlite::{Connection, OptionalExtension, params};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

const BAD: Error = Error::bad("invalid_config");
const MAX_TIME: i64 = 253_402_300_799;
fn everybody() -> u16 {
    10_000
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Target {
    Global {},
    Level {
        min: u32,
        max: u32,
    },
    Role {
        role: i64,
    },
    Group {
        members: Vec<i64>,
    },
    Platform {
        platform: String,
        version: Option<String>,
    },
    User {
        account: i64,
    },
    Device {
        account: i64,
        device_id: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    id: String,
    target: Target,
    #[serde(default)]
    priority: i16,
    #[serde(default = "everybody")]
    rollout: u16,
    starts_at: Option<i64>,
    ends_at: Option<i64>,
    // Preserve the difference between an omitted field and an explicit null.
    settings: Value,
}

fn account_id(id: i64) -> bool {
    (1_000_000_000..2_000_000_000).contains(&id)
}
fn identifier(s: &str, limit: usize) -> bool {
    !s.is_empty()
        && s.len() <= limit
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

impl Target {
    fn tier(&self) -> u8 {
        match self {
            Self::Global { .. } => 0,
            Self::Level { .. } => 1,
            Self::Role { .. } | Self::Group { .. } => 2,
            Self::Platform { .. } => 3,
            Self::User { .. } => 4,
            Self::Device { .. } => 5,
        }
    }
    fn valid(&self) -> bool {
        match self {
            Self::Global {} => true,
            Self::Level { min, max } => min <= max,
            Self::Role { role } => *role > 0,
            Self::Group { members } => {
                (1..=256).contains(&members.len())
                    && members.iter().all(|id| account_id(*id))
                    && members.iter().collect::<HashSet<_>>().len() == members.len()
            }
            Self::Platform { platform, version } => {
                matches!(platform.as_str(), "windows" | "macos" | "ios" | "android")
                    && version
                        .as_ref()
                        .is_none_or(|v| v.len() <= 96 && VersionReq::parse(v).is_ok())
            }
            Self::User { account } => account_id(*account),
            Self::Device { account, device_id } => {
                account_id(*account) && identifier(device_id, 96)
            }
        }
    }
    fn matches(&self, who: &Audience) -> bool {
        match self {
            Self::Global {} => true,
            Self::Level { min, max } => (i64::from(*min)..=i64::from(*max)).contains(&who.level),
            Self::Role { role } => who.roles.contains(role),
            Self::Group { members } => members.contains(&who.id),
            Self::Platform { platform, version } => {
                *platform == who.platform
                    && version.as_ref().is_none_or(|v| {
                        who.version.as_ref().is_some_and(|ver| {
                            VersionReq::parse(v).is_ok_and(|req| req.matches(ver))
                        })
                    })
            }
            Self::User { account } => *account == who.id,
            Self::Device { account, device_id } => *account == who.id && *device_id == who.device,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Audience {
    pub(crate) id: i64,
    level: i64,
    roles: HashSet<i64>,
    device: String,
    platform: String,
    version: Option<Version>,
    icons: u32,
}
fn audience(db: &Connection, id: i64, device: &str) -> Result<Audience> {
    let mut who = db.query_row(
        "SELECT a.level,d.platform,d.app_version,d.icon_pack_version FROM accounts a
         JOIN devices d ON d.account=a.id WHERE a.id=? AND NOT a.disabled AND d.device_id=?",
        params![id, device],
        |r| {
            Ok(Audience {
                id,
                level: r.get(0)?,
                roles: HashSet::from([1]),
                device: device.into(),
                platform: r.get(1)?,
                version: Version::parse(&r.get::<_, String>(2)?).ok(),
                icons: r.get(3)?,
            })
        },
    )?;
    let mut roles = db.prepare_cached("SELECT role FROM user_roles WHERE account=?")?;
    for role in roles.query_map([id], |r| r.get::<_, i64>(0))? {
        who.roles.insert(role?);
    }
    Ok(who)
}

impl Rule {
    fn selected(&self, who: &Audience) -> bool {
        if self.rollout == 0 || !self.target.matches(who) {
            return false;
        }
        if self.rollout == 10_000 {
            return true;
        }
        // A stable per-account cohort. Expanding a rollout includes everyone
        // who already matched, even across a reconnect or a new revision.
        let mut hash = Sha256::new();
        hash.update(b"rble:config:1");
        hash.update(who.id.to_be_bytes());
        hash.update(self.id.as_bytes());
        let [a, b, c, d, ..]: [u8; 32] = hash.finalize().into();
        u32::from_be_bytes([a, b, c, d]) % 10_000 < u32::from(self.rollout)
    }
}

// JSON Merge Patch for the whitelisted presentation fields. Visual and icon
// descriptors are atomic: a new base cannot inherit an unrelated animation.
fn merge(settings: &mut Value, patch: &Value) {
    let Some(properties) = patch.as_object() else {
        *settings = patch.clone();
        return;
    };
    if !settings.is_object() {
        *settings = json!({});
    }
    for (name, value) in properties {
        if value.is_null() {
            if let Some(obj) = settings.as_object_mut() {
                obj.remove(name);
            }
        } else if matches!(name.as_str(), "background" | "splash" | "icon") {
            settings[name] = value.clone();
        } else {
            merge(&mut settings[name], value);
        }
    }
}

fn decode(settings: Value) -> Result<Settings> {
    let config: Settings = serde_json::from_value(settings).map_err(|_| BAD)?;
    if !config.valid() {
        return Err(BAD);
    }
    Ok(config)
}

// A rule can only refer to confirmed public visual assets. Never expose a
// channel object, a private attachment or a release artifact in a theme.
fn asset(
    db: &Connection,
    key: &str,
    animated: Option<&str>,
    purpose: &str,
    files: &mut Resources,
) -> Result<bool> {
    let raw = db.prepare_cached(
        "SELECT u.request FROM media_objects m JOIN upload_intents u ON u.id=m.upload_id
         WHERE m.object_key=?1 AND m.kind='primary' AND u.state='confirmed'
         AND json_extract(u.request,'$.purpose')=?2 AND (?3 IS NULL OR EXISTS (
          SELECT 1 FROM media_objects x WHERE x.upload_id=u.id AND x.kind='animated' AND x.object_key=?3))")?
        .query_row(params![key,purpose,animated], |r| r.get::<_,String>(0)).optional()?;
    let Some(raw) = raw else { return Ok(false) };
    let meta: Upload = serde_json::from_str(&raw)?;
    if let Some(name) = animated {
        files.insert(name.into(), meta.variant.ok_or(Error::STORAGE)?);
    }
    files.insert(key.into(), meta.primary);
    Ok(true)
}

fn visuals(db: &Connection, settings: &mut Settings, strict: bool) -> Result<Resources> {
    let mut files = Resources::new();
    for item in [&mut settings.background, &mut settings.splash] {
        if let Some(v) = item
            && !asset(
                db,
                &v.static_key,
                v.animated_key.as_deref(),
                "cosmetic",
                &mut files,
            )?
        {
            if strict {
                return Err(BAD);
            }
            *item = None;
        }
    }
    if let Some(icon) = &mut settings.icon
        && let Some(k) = &icon.custom_icon_key
        && !asset(db, k, None, "icon", &mut files)?
    {
        if strict {
            return Err(BAD);
        }
        icon.custom_icon_key = None;
    }
    Ok(files)
}

fn validate(db: &Connection, rules: &mut [Rule]) -> Result<()> {
    if rules.len() > 128 {
        return Err(BAD);
    }
    let mut ids = HashSet::new();
    for r in rules.iter() {
        if !identifier(&r.id, 48)
            || !ids.insert(&r.id)
            || !r.target.valid()
            || r.rollout > 10_000
            || [r.starts_at, r.ends_at]
                .into_iter()
                .flatten()
                .any(|t| !(1..=MAX_TIME).contains(&t))
            || matches!((r.starts_at,r.ends_at),(Some(a),Some(b)) if a>=b)
            || !r.settings.is_object()
        {
            return Err(BAD);
        }
        let mut settings = decode(r.settings.clone())?;
        visuals(db, &mut settings, true)?;
    }
    sort(rules);
    Ok(())
}
fn sort(rules: &mut [Rule]) {
    rules.sort_unstable_by(|a, b| {
        (a.target.tier(), a.priority, &a.id).cmp(&(b.target.tier(), b.priority, &b.id))
    });
}

fn resolve(
    db: &Connection,
    revision: i64,
    rules: &[Rule],
    who: &Audience,
    now: i64,
) -> Result<(Snapshot, Vec<String>)> {
    let mut merged = json!({});
    let mut matched = Vec::new();
    let mut next: Option<i64> = None;
    for r in rules {
        if !r.selected(who) || r.ends_at.is_some_and(|t| t <= now) {
            continue;
        }
        if let Some(t) = r.starts_at
            && t > now
        {
            next = Some(next.map_or(t, |x| x.min(t)));
            continue;
        }
        if let Some(t) = r.ends_at {
            next = Some(next.map_or(t, |x| x.min(t)));
        }
        merge(&mut merged, &r.settings);
        matched.push(r.id.clone());
    }
    Ok((finish(db, revision, next, who, merged, false)?, matched))
}

fn finish(
    db: &Connection,
    revision: i64,
    next: Option<i64>,
    who: &Audience,
    merged: Value,
    mut upgrade: bool,
) -> Result<Snapshot> {
    let mut settings = decode(merged)?;
    if matches!(who.platform.as_str(), "ios" | "android")
        && let Some(icon) = &mut settings.icon
    {
        icon.custom_icon_key = None;
        if icon
            .min_icon_pack_version
            .is_some_and(|min| who.icons < min)
        {
            upgrade = true;
            *icon = Icon {
                preset_icon_id: Some("default".into()),
                ..Default::default()
            };
        }
    }
    let files = visuals(db, &mut settings, false)?;
    Ok(Snapshot::with_resources(
        revision, next, settings, upgrade, files,
    ))
}

/// A hook can adjust the same visual properties as a normal published rule.
/// Device compatibility and confirmed public media checks still run last.
pub(crate) fn overlay(
    db: &Connection,
    who: &Audience,
    base: &Snapshot,
    patch: &Value,
) -> Result<Snapshot> {
    if !patch.is_object() {
        return Err(BAD);
    }
    // Validate before applying mobile icon fallback, including keys that
    // this particular device cannot use.
    visuals(db, &mut decode(patch.clone())?, true)?;
    let mut value = serde_json::to_value(&base.settings)?;
    merge(&mut value, patch);
    let previous = patch.get("icon").is_none() && base.icon_update_required;
    finish(db, base.revision, base.next_change, who, value, previous)
}

pub(crate) fn current(db: &Connection) -> Result<i64> {
    Ok(db.query_row(
        "SELECT coalesce(max(revision),0) FROM config_revisions",
        [],
        |r| r.get(0),
    )?)
}
fn load(db: &Connection, revision: i64) -> Result<Vec<Rule>> {
    if revision == 0 {
        return Ok(Vec::new());
    }
    let s: String = db.query_row(
        "SELECT rules FROM config_revisions WHERE revision=?",
        [revision],
        |r| r.get(0),
    )?;
    serde_json::from_str(&s).map_err(|_| Error::STORAGE)
}

#[derive(Serialize)]
pub(crate) struct Resolved {
    pub snapshot: Snapshot,
    #[serde(skip)]
    pub who: Audience,
    matched: Vec<String>,
    at: i64,
}
pub(crate) fn snapshot(db: &Connection, t: i64, a: &Actor) -> Result<Resolved> {
    let device = db.query_row(
        "SELECT device_id FROM sessions WHERE account=? AND id=?",
        params![a.id, a.session],
        |r| r.get::<_, String>(0),
    )?;
    let who = audience(db, a.id, &device)?;
    let revision = current(db)?;
    let rules = load(db, revision)?;
    let (snapshot, matched) = resolve(db, revision, &rules, &who, t)?;
    Ok(Resolved {
        snapshot,
        who,
        matched,
        at: t,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    account: i64,
    device_id: String,
    at: Option<i64>,
    rules: Option<Vec<Rule>>,
}
pub(crate) fn preview(db: &Connection, t: i64, a: &Actor, input: Preview) -> Result<Resolved> {
    a.require(Permissions::CONFIG_PUBLISH)?;
    if input.account != a.id {
        a.require(Permissions::MEMBERS_VIEW | Permissions::USERS_MANAGE)?;
    }
    let at = input.at.unwrap_or(t);
    if !(1..=MAX_TIME).contains(&at) {
        return Err(BAD);
    }
    let who = audience(db, input.account, &input.device_id)?;
    let rev = current(db)?;
    let rules = match input.rules {
        Some(mut draft) => {
            validate(db, &mut draft)?;
            draft
        }
        None => load(db, rev)?,
    };
    let (config, matched) = resolve(db, rev, &rules, &who, at)?;
    Ok(Resolved {
        snapshot: config,
        who,
        matched,
        at,
    })
}

pub fn read(db: &Connection, a: &Actor) -> Result<Value> {
    a.require(Permissions::CONFIG_PUBLISH)?;
    let revision = current(db)?;
    let mut query=db.prepare_cached(
        "SELECT revision,published_at,actor,restored_from FROM config_revisions ORDER BY revision DESC LIMIT 30")?;
    let history=query.query_map([],|r|Ok(json!({"revision":r.get::<_,i64>(0)?,
        "published_at":r.get::<_,i64>(1)?,"actor":r.get::<_,i64>(2)?,"restored_from":r.get::<_,Option<i64>>(3)?})))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"revision":revision,"rules":load(db,revision)?,"history":history}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Publish {
    expected_revision: i64,
    rules: Vec<Rule>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rollback {
    expected_revision: i64,
    revision: i64,
}
pub fn publish(db: &Connection, now: i64, a: &Actor, p: Publish) -> Result<Value> {
    save(db, now, a, p, None)
}
pub fn rollback(db: &Connection, now: i64, a: &Actor, p: Rollback) -> Result<Value> {
    a.require(Permissions::CONFIG_PUBLISH)?;
    if p.revision < 0 || p.revision >= p.expected_revision {
        return Err(BAD);
    }
    let rules = load(db, p.revision)?;
    save(
        db,
        now,
        a,
        Publish {
            expected_revision: p.expected_revision,
            rules,
        },
        Some(p.revision),
    )
}
fn save(
    db: &Connection,
    now: i64,
    a: &Actor,
    mut p: Publish,
    previous: Option<i64>,
) -> Result<Value> {
    a.require(Permissions::CONFIG_PUBLISH)?;
    if current(db)? != p.expected_revision {
        return Err(Error::conflict("config_changed"));
    }
    validate(db, &mut p.rules)?;
    let raw = serde_json::to_string(&p.rules)?;
    // Even a normalized document must round-trip through the 32 KiB API.
    if raw.len() > 30 * 1024 {
        return Err(BAD);
    }
    db.execute(
        "INSERT INTO config_revisions(actor,published_at,restored_from,rules) VALUES (?,?,?,?)",
        params![a.id, now, previous, raw],
    )?;
    let revision = db.last_insert_rowid();
    let action = if previous.is_some() {
        "config.rolled_back"
    } else {
        "config.published"
    };
    events::record(
        db,
        now,
        Some(a.id),
        action,
        revision,
        None,
        json!({"restored_from":previous}),
    )?;
    invalidate(db, now, revision)?;
    read(db, a)
}

// Public invalidations carry no policy, actor, group or device information.
pub(crate) fn invalidate(db: &Connection, now: i64, revision: i64) -> Result<()> {
    db.execute(
        "INSERT INTO outbox(event_id,type,occurred_at,aggregate_type,aggregate_id,
        aggregate_revision,request_id,payload) VALUES (?,'config.changed',?,'config',1,?,?,'{}')",
        params![
            crate::security::random_key(),
            now,
            revision,
            crate::security::random_key()
        ],
    )?;
    Ok(())
}
pub fn withdrawn(db: &Connection, now: i64, upload: i64) -> Result<()> {
    let revision = current(db)?;
    if revision > 0
        && db
            .prepare_cached(
                "SELECT 1 FROM config_revisions c JOIN media_objects m
        ON instr(c.rules,m.object_key)>0 WHERE c.revision=? AND m.upload_id=?",
            )?
            .exists([revision, upload])?
    {
        invalidate(db, now, revision)?;
    }
    Ok(())
}
