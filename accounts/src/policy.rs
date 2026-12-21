//! Hierarchical permissions. Administrator powers cannot be minted by resource overrides.
use crate::{Error, Result, events, security::valid_text};
use bitflags::bitflags;
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};

bitflags! {
    #[derive(Clone,Copy,Debug,PartialEq,Eq)]
    pub struct Permissions:i64 {
        const VOICE_CONNECT=1<<0;
        const MEMBERS_VIEW=1<<1;
        const USERS_MANAGE=1<<2;
        const INVITES_MANAGE=1<<3;
        const ROLES_MANAGE=1<<4;
        const COSMETICS_MANAGE=1<<5;
        const COSMETICS_GRANT=1<<6;
        const AUDIT_READ=1<<7;
        const CHANNEL_VIEW=1<<8;
        const MESSAGES_SEND=1<<9;
        const THREADS_CREATE=1<<10;
        const MEDIA_UPLOAD=1<<11;
        const MENTION_ALL=1<<12;
        const MESSAGES_MODERATE=1<<13;
        const CONFIG_PUBLISH=1<<14;
        const RELEASE_PUBLISH=1<<15;
        const PLUGINS_MANAGE=1<<16;
        const BOTS_MANAGE=1<<17;
        const IP_HISTORY_VIEW=1<<18;
        const CHANNELS_MANAGE=1<<19;
        const MESSAGES_PIN=1<<20;
        const MEDIA_MANAGE=1<<21;
        const STATUS_VIEW=1<<22;
        const FILES_UPLOAD=1<<23;
    }
}
use Permissions as P;
pub const MEMBER: i64 = 1;
pub const OWNER: i64 = 2;
const SCOPED: P = P::VOICE_CONNECT
    .union(P::CHANNEL_VIEW)
    .union(P::MESSAGES_SEND)
    .union(P::THREADS_CREATE)
    .union(P::MEDIA_UPLOAD)
    .union(P::FILES_UPLOAD)
    .union(P::MENTION_ALL)
    .union(P::MESSAGES_MODERATE)
    .union(P::MESSAGES_PIN);

pub fn seed(db: &Connection) -> Result<()> {
    db.execute("INSERT INTO roles(id,name,priority,permissions,protected) VALUES (1,'Member',0,?,1),(2,'Owner',1000000,?,1)",
        params![P::VOICE_CONNECT.bits(),P::all().bits()])?;
    Ok(())
}

#[derive(Clone)]
pub struct Actor {
    // Set from a trusted service option only after verifying a member session.
    pub unmetered: bool,
    pub id: i64,
    pub session: String,
    pub permissions: P,
    pub priority: i64,
    pub owner: bool,
}
impl Actor {
    fn can_edit_permissions(&self, id: i64, priority: i64, bits: i64, protected: bool) -> bool {
        match id {
            OWNER => false,
            // Ownership is established from user_roles during authentication.
            // Even the union of every delegable bit cannot confer it.
            MEMBER => self.owner,
            _ => !protected && priority < self.priority && bits & !self.permissions.bits() == 0,
        }
    }

    pub fn can_administer(&self) -> bool {
        self.permissions.intersects(
            P::MEMBERS_VIEW
                | P::USERS_MANAGE
                | P::INVITES_MANAGE
                | P::ROLES_MANAGE
                | P::COSMETICS_MANAGE
                | P::COSMETICS_GRANT
                | P::AUDIT_READ
                | P::MEDIA_MANAGE
                | P::CONFIG_PUBLISH
                | P::RELEASE_PUBLISH
                | P::BOTS_MANAGE
                | P::PLUGINS_MANAGE
                | P::STATUS_VIEW
                | P::CHANNELS_MANAGE,
        )
    }
    pub fn require(&self, permission: P) -> Result<()> {
        if self.permissions.contains(permission) {
            Ok(())
        } else {
            Err(Error::FORBIDDEN)
        }
    }
    pub fn manage(&self, db: &Connection, target: i64) -> Result<()> {
        if target == self.id {
            return Err(Error::conflict("self_lockout"));
        }
        if !db
            .prepare("SELECT 1 FROM accounts a WHERE id=? AND NOT EXISTS(SELECT 1 FROM extensions WHERE id=a.id)")?
            .exists([target])?
        {
            return Err(Error::NOT_FOUND);
        }
        let other = resolve(db, target, String::new(), &[])?;
        // A password reset or role reassignment must never grant a privilege
        // through a lower-ranked account that the actor doesn't have.
        if !self.can_manage(&other) {
            return Err(Error::FORBIDDEN);
        }
        Ok(())
    }

    pub(crate) fn can_manage(&self, other: &Actor) -> bool {
        self.id != other.id
            && self.permissions.contains(other.permissions)
            && (other.priority < self.priority || (self.owner && other.owner))
    }
}

/// Aggregate role grants once, whether authorizing one request or projecting
/// controls for an entire voice roster. Resource overrides cannot grant admin rights.
#[derive(Default)]
struct Grants {
    bits: i64,
    priority: i64,
    owner: bool,
}

impl Grants {
    fn add(&mut self, role: i64, rank: i64, mask: i64) {
        self.priority = self.priority.max(rank);
        self.bits |= mask;
        self.owner |= role == OWNER;
    }

    fn permissions(&self) -> i64 {
        // Peer addresses are restricted to built-in administrators.
        if self.owner {
            self.bits
        } else {
            self.bits & !P::IP_HISTORY_VIEW.bits()
        }
    }
}

pub(crate) fn voice_controls(
    db: &Connection,
    actor: &Actor,
    members: &[i64],
) -> Result<std::collections::BTreeMap<i64, bool>> {
    let mut controls = std::collections::BTreeMap::new();
    if members.is_empty() || !actor.permissions.contains(P::USERS_MANAGE) {
        return Ok(controls);
    }
    let mut stmt = db.prepare_cached(
        "WITH visible(account) AS (SELECT DISTINCT value FROM json_each(?1))
         SELECT v.account, r.id,r.priority,r.permissions,m.account IS NOT NULL
         FROM visible v JOIN roles r ON r.id=1 OR r.id IN (SELECT role FROM user_roles WHERE account=v.account)
         LEFT JOIN voice_mutes m ON m.account=v.account
         WHERE v.account<>?2 AND NOT EXISTS(SELECT 1 FROM extensions WHERE id=v.account)",
    )?;
    let mut rows = stmt.query(params![serde_json::to_string(members)?, actor.id])?;
    let mut targets = std::collections::BTreeMap::<i64, (Grants, bool)>::new();
    while let Some(row) = rows.next()? {
        let (grants, muted) = targets.entry(row.get(0)?).or_default();
        grants.add(row.get(1)?, row.get(2)?, row.get(3)?);
        *muted = row.get(4)?;
    }
    for (id, (grants, muted)) in targets {
        let target = Actor {
            unmetered: false,
            id,
            session: String::new(),
            permissions: P::from_bits(grants.permissions()).ok_or(Error::STORAGE)?,
            priority: grants.priority,
            owner: grants.owner,
        };
        if !target.owner && actor.can_manage(&target) {
            controls.insert(id, muted);
        }
    }
    Ok(controls)
}

pub fn resolve(db: &Connection, id: i64, session: String, scopes: &[(&str, i64)]) -> Result<Actor> {
    let mut roles=db.prepare_cached("SELECT id,priority,permissions FROM roles WHERE id=1 OR id IN (SELECT role FROM user_roles WHERE account=?)")?;
    let mut grants = Grants::default();
    let mut rows = roles.query([id])?;
    while let Some(row) = rows.next()? {
        grants.add(row.get(0)?, row.get(1)?, row.get(2)?);
    }
    let mut bits = grants.permissions();
    let mut lookup=db.prepare_cached("SELECT CASE WHEN o.subject='user' THEN 1000001 ELSE r.priority END AS rank,o.allow,o.deny
        FROM permission_overrides o LEFT JOIN roles r ON o.subject='role' AND r.id=o.subject_id
        WHERE scope=? AND resource=? AND ((o.subject='user' AND o.subject_id=?) OR
        (o.subject='role' AND (r.id=1 OR r.id IN (SELECT role FROM user_roles WHERE account=?)))) ORDER BY rank")?;
    for (scope, key) in scopes {
        let mut overrides = lookup.query(params![scope, key, id, id])?;
        let (mut last, mut allow, mut deny) = (-1, 0, 0);
        while let Some(r) = overrides.next()? {
            let rank: i64 = r.get(0)?;
            if rank != last {
                bits = (bits | allow) & !deny;
                (last, allow, deny) = (rank, 0, 0);
            }
            allow |= r.get::<_, i64>(1)? & SCOPED.bits();
            deny |= r.get::<_, i64>(2)? & SCOPED.bits();
        }
        bits = (bits | allow) & !deny;
    }
    Ok(Actor {
        unmetered: false,
        id,
        session,
        permissions: P::from_bits(bits).ok_or(Error::STORAGE)?,
        priority: grants.priority,
        owner: grants.owner,
    })
}
pub fn metadata(input: &Value) -> Result<String> {
    let data = input.to_string();
    if !input.is_object() || data.len() > 4096 {
        return Err(Error::bad("invalid_metadata"));
    }
    Ok(data)
}
fn mask(s: &str) -> Result<P> {
    s.parse::<i64>()
        .ok()
        .and_then(P::from_bits)
        .ok_or(Error::bad("unknown_permissions"))
}
fn empty_object() -> Value {
    json!({})
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleInput {
    pub name: String,
    pub priority: i64,
    pub permissions: String,
    #[serde(default = "empty_object")]
    pub metadata: Value,
}
fn access_changed(db: &Connection, now: i64, actor: &Actor) -> Result<()> {
    // Invalidate cached capabilities without broadcasting any role,
    // member ID, audit entry or permission mask.
    events::record(
        db,
        now,
        Some(actor.id),
        "directory.changed",
        0,
        None,
        json!({"access": true}),
    )
}

pub fn save_role(
    db: &Connection,
    now: i64,
    actor: &Actor,
    id: Option<i64>,
    input: RoleInput,
) -> Result<Value> {
    actor.require(P::ROLES_MANAGE)?;
    let bits = mask(&input.permissions)?;
    let meta = metadata(&input.metadata)?;
    let member = id == Some(MEMBER);
    if id == Some(OWNER) || (member && !actor.owner) {
        return Err(Error::FORBIDDEN);
    }
    if !valid_text(&input.name, 48)
        || input.name.trim().is_empty()
        || (!member && input.priority < 1)
    {
        return Err(Error::bad("invalid_role"));
    }
    if input.priority >= actor.priority
        || !actor.permissions.contains(bits)
        || bits.contains(P::IP_HISTORY_VIEW)
    {
        return Err(Error::FORBIDDEN);
    }
    if !member
        && db
            .prepare("SELECT 1 FROM roles WHERE name=? AND id<>?")?
            .exists(params![input.name, id.unwrap_or(0)])?
    {
        return Err(Error::conflict("role_exists"));
    }
    let role = if member {
        // The implicit role stays protected from assignment and plugin grants.
        // Only its permission mask is mutable, even through a hand-written PUT.
        if input.priority != 0
            || db.execute(
                "UPDATE roles SET permissions=? WHERE id=1 AND protected=1 AND priority=0
             AND name=? COLLATE BINARY AND metadata=?",
                params![bits.bits(), input.name, meta],
            )? != 1
        {
            return Err(Error::FORBIDDEN);
        }
        MEMBER
    } else if let Some(id) = id {
        let (rank, old, protected): (i64, i64, bool) = db.query_row(
            "SELECT priority,permissions,protected FROM roles WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if !actor.can_edit_permissions(id, rank, old, protected) {
            return Err(Error::FORBIDDEN);
        }
        db.execute(
            "UPDATE roles SET name=?,priority=?,permissions=?,metadata=? WHERE id=?",
            params![input.name, input.priority, bits.bits(), meta, id],
        )?;
        id
    } else {
        db.execute(
            "INSERT INTO roles(id,name,priority,permissions,metadata)
             SELECT 1+max(coalesce((SELECT max(id) FROM retired_roles),0),max(id)),?,?,?,? FROM roles",
            params![input.name, input.priority, bits.bits(), meta],
        )?;
        db.last_insert_rowid()
    };
    if id.is_some() {
        access_changed(db, now, actor)?;
    }
    events::record(db, now, Some(actor.id), "role.saved", role, None, json!({}))?;
    Ok(json!({"id":role}))
}
// Role overrides can themselves allow or deny access. Delegates must own all
// of those bits before they can change who receives them, or delete the role.
fn manageable_role(db: &Connection, actor: &Actor, role: i64, allow_owner: bool) -> Result<()> {
    if role == OWNER && allow_owner && actor.owner {
        return Ok(());
    }
    if role <= OWNER {
        return Err(Error::FORBIDDEN);
    }
    let (rank, bits, protected) = db
        .prepare_cached("SELECT priority,permissions,protected FROM roles WHERE id=?")?
        .query_row([role], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    if !actor.can_edit_permissions(role,rank,bits,protected) ||
       db.prepare_cached("SELECT 1 FROM permission_overrides WHERE subject='role' AND subject_id=? AND (allow|deny)&~? != 0")?
         .exists(params![role,actor.permissions.bits()])? {return Err(Error::FORBIDDEN)}
    Ok(())
}

fn change_member(
    db: &Connection,
    now: i64,
    actor: &Actor,
    user: i64,
    add: &[i64],
    remove: &[i64],
) -> Result<bool> {
    let mut changed = false;
    for (&role, grant) in remove
        .iter()
        .map(|id| (id, false))
        .chain(add.iter().map(|id| (id, true)))
    {
        let rows = if grant {
            let inserted = db
                .prepare_cached("INSERT OR IGNORE INTO user_roles(account,role) VALUES(?,?)")?
                .execute(params![user, role])?;
            if role == OWNER {
                db.execute("DELETE FROM voice_mutes WHERE account=?", [user])?;
            }
            // Converting a plugin reward to an explicit grant protects it from
            // later plugin revocation, even if the membership already existed.
            inserted
                + db.prepare_cached("DELETE FROM plugin_roles WHERE account=? AND role=?")?
                    .execute(params![user, role])?
        } else {
            db.prepare_cached("DELETE FROM user_roles WHERE account=? AND role=?")?
                .execute(params![user, role])?
        };
        if rows == 0 {
            continue;
        }
        changed = true;
        events::record(
            db,
            now,
            Some(actor.id),
            "role.changed",
            user,
            Some(user),
            json!({"role_id":role,"granted":grant}),
        )?;
    }
    if changed {
        // Materialize new bindings before detaching the old ones so a single
        // transfer can keep the same worn cosmetic and its badge position.
        crate::cosmetics::groups::sync_member(db, now, user)?;
        for &role in remove {
            crate::cosmetics::groups::detach_member(db, now, actor.id, user, role)?;
        }
        crate::auth::invalidate(db, user, now)?;
    }
    Ok(changed)
}
pub fn set_role(
    db: &Connection,
    now: i64,
    actor: &Actor,
    user: i64,
    role: i64,
    grant: bool,
) -> Result<Value> {
    actor.require(P::ROLES_MANAGE)?;
    actor.manage(db, user)?;
    manageable_role(db, actor, role, true)?;
    if grant {
        change_member(db, now, actor, user, &[role], &[])?;
    } else {
        change_member(db, now, actor, user, &[], &[role])?;
    }
    Ok(json!({"ok":true}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    users: Vec<i64>,
    #[serde(default)]
    add: Vec<i64>,
    #[serde(default)]
    remove: Vec<i64>,
}
pub fn batch(db: &Connection, now: i64, actor: &Actor, input: Batch) -> Result<Value> {
    use std::collections::BTreeSet;
    actor.require(P::ROLES_MANAGE)?;
    let Batch { users, add, remove } = input;
    let n = add.len() + remove.len();
    if !(1..=100).contains(&users.len())
        || !(1..=16).contains(&n)
        || users.iter().any(|&x| x <= 0)
        || users.iter().collect::<BTreeSet<_>>().len() != users.len()
        || add.iter().chain(&remove).collect::<BTreeSet<_>>().len() != n
    {
        return Err(Error::bad("invalid_role_batch"));
    }
    for &role in add.iter().chain(&remove) {
        manageable_role(db, actor, role, false)?;
    }
    for &user in &users {
        actor.manage(db, user)?;
    }
    let mut affected = 0;
    for &user in &users {
        if change_member(db, now, actor, user, &add, &remove)? {
            affected += 1
        }
    }
    events::record(
        db,
        now,
        Some(actor.id),
        "role.batch",
        actor.id,
        None,
        json!({"affected":affected,"add":add,"remove":remove}),
    )?;
    Ok(json!({"affected":affected,"unchanged":users.len()-affected}))
}

pub fn delete_role(db: &Connection, now: i64, actor: &Actor, role: i64) -> Result<Value> {
    actor.require(P::ROLES_MANAGE)?;
    manageable_role(db, actor, role, false)?;
    let users = db
        .prepare("SELECT account FROM user_roles WHERE role=?")?
        .query_map([role], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for &user in &users {
        if user != actor.id || !actor.owner {
            actor.manage(db, user)?;
        }
    }
    crate::cosmetics::groups::detach_role(db, now, actor.id, role)?;
    db.execute(
        "DELETE FROM permission_overrides WHERE subject='role' AND subject_id=?",
        [role],
    )?;
    db.execute("INSERT INTO retired_roles(id) VALUES(?)", [role])?;
    db.execute("DELETE FROM roles WHERE id=?", [role])?;
    for &user in &users {
        if user != actor.id {
            crate::auth::invalidate(db, user, now)?;
        }
        events::record(
            db,
            now,
            Some(actor.id),
            "role.changed",
            user,
            Some(user),
            json!({"role_id":role,"granted":false}),
        )?;
    }
    access_changed(db, now, actor)?;
    events::record(
        db,
        now,
        Some(actor.id),
        "role.deleted",
        role,
        None,
        json!({"affected":users.len()}),
    )?;
    Ok(json!({"affected":users.len()}))
}
pub fn roles(db: &Connection, actor: &Actor) -> Result<Value> {
    actor.require(P::ROLES_MANAGE)?;
    let mut q=db.prepare("SELECT id,name,priority,permissions,metadata,protected,(SELECT count(*) FROM user_roles u WHERE u.role=roles.id) FROM roles ORDER BY priority DESC,id")?;
    let values = q
        .query_map([], |r| {
            let (id, priority, bits, protected) = (r.get(0)?, r.get(2)?, r.get(3)?, r.get(5)?);
            let editable = actor.can_edit_permissions(id, priority, bits, protected);
            Ok(json!({"id":id,"name":r.get::<_,String>(1)?,
                "priority":priority,"permissions":bits.to_string(),
                "metadata":serde_json::from_str::<Value>(&r.get::<_,String>(4)?).unwrap_or_default(),
                "protected":protected, "can_edit_permissions":editable,"member_count":r.get::<_,i64>(6)?}))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"roles":values}))
}
pub fn overrides(db: &Connection, actor: &Actor, page: &crate::users::Page) -> Result<Value> {
    actor.require(P::ROLES_MANAGE)?;
    let mut query = db.prepare(
        "SELECT rowid,scope,resource,subject,subject_id,allow,deny FROM permission_overrides
        WHERE rowid>? AND (allow<>0 OR deny<>0) ORDER BY rowid LIMIT ?",
    )?;
    let rows = query
        .query_map(params![page.cursor, page.limit()?], |r| {
            Ok(json!({
                "id":r.get::<_,i64>(0)?,"scope":r.get::<_,String>(1)?,"resource":r.get::<_,i64>(2)?,
                "subject":r.get::<_,String>(3)?,"subject_id":r.get::<_,i64>(4)?,
                "allow":r.get::<_,i64>(5)?.to_string(),"deny":r.get::<_,i64>(6)?.to_string()
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"overrides":rows}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OverrideInput {
    scope: String,
    resource: i64,
    subject: String,
    subject_id: i64,
    allow: String,
    deny: String,
}
pub fn set_override(db: &Connection, now: i64, actor: &Actor, i: OverrideInput) -> Result<Value> {
    actor.require(P::ROLES_MANAGE)?;
    let allow = mask(&i.allow)?;
    let deny = mask(&i.deny)?;
    if !matches!(
        i.scope.as_str(),
        "server" | "group" | "channel" | "resource"
    ) || i.resource < 0
        || allow.intersects(deny)
        || !SCOPED.contains(allow | deny)
    {
        return Err(Error::bad("invalid_override"));
    }
    if !actor.permissions.contains(allow | deny) {
        return Err(Error::FORBIDDEN);
    }
    match i.subject.as_str() {
        "role" if i.subject_id == OWNER || (i.subject_id == MEMBER && !actor.owner) => {
            return Err(Error::FORBIDDEN);
        }
        "role" => {
            let rank: i64 = db.query_row(
                "SELECT priority FROM roles WHERE id=?",
                [i.subject_id],
                |r| r.get(0),
            )?;
            if rank >= actor.priority {
                return Err(Error::FORBIDDEN);
            }
        }
        "user" => actor.manage(db, i.subject_id)?,
        _ => return Err(Error::bad("invalid_subject")),
    }
    // Clearing a denial is itself a grant. A delegate may not erase or
    // replace rules over bits outside their own authority.
    let key = params![i.scope, i.resource, i.subject, i.subject_id];
    let previous: i64 = db.query_row(
        "SELECT coalesce((SELECT allow|deny FROM permission_overrides
        WHERE scope=? AND resource=? AND subject=? AND subject_id=?),0)",
        key,
        |r| r.get(0),
    )?;
    if previous & !actor.permissions.bits() != 0 {
        return Err(Error::FORBIDDEN);
    }
    if (allow | deny).is_empty() {
        db.execute("DELETE FROM permission_overrides WHERE scope=? AND resource=? AND subject=? AND subject_id=?",key)?;
    } else {
        db.execute("INSERT INTO permission_overrides VALUES(?,?,?,?,?,?) ON CONFLICT(scope,resource,subject,subject_id)
            DO UPDATE SET allow=excluded.allow,deny=excluded.deny",params![i.scope,i.resource,i.subject,i.subject_id,allow.bits(),deny.bits()])?;
    }
    access_changed(db, now, actor)?;
    events::record(
        db,
        now,
        Some(actor.id),
        "role.override",
        i.resource,
        None,
        json!({"scope":i.scope,"subject":i.subject,"subject_id":i.subject_id}),
    )?;
    Ok(json!({"ok":true}))
}
