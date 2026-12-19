//! Extensions have their own credentials and event subscriptions. The disabled
//! author is only a stable display identity for existing chat clients.
mod bots;
mod feed;
mod guest;
mod hooks;
mod host;
pub(crate) use hooks::Submission;
mod plugins;
mod worker;

use crate::{
    Error, Result, Service, auth, events,
    policy::{self, Actor, Permissions as P},
    security::{Limits, valid_text},
};
use axum::Router;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub(crate) use bots::authorize;
pub(crate) use feed::batch;

#[derive(Default)]
pub(crate) struct Runtime {
    limits: Limits,
    plugins: plugins::Cache,
    activated: tokio::sync::Notify,
    pub(crate) streams: Arc<Mutex<HashMap<i64, usize>>>,
}

pub(crate) fn routes() -> Router<Service> {
    bots::routes().merge(plugins::routes())
        .route("/admin/extensions", axum::routing::get(|axum::extract::State(s):axum::extract::State<Service>,k:crate::api::Bearer|async move{
            s.view(k, |db,_,a| catalogue(db,a)).await
        }))
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Capability {
    ReadText,
    SendMessages,
    SendCards,
    KeyValue,
    Profile,
    Metadata,
    Cosmetics,
    Roles,
}
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Scope {
    channels: Vec<String>,
    events: Vec<String>,
    capabilities: Vec<Capability>,
}

fn unique<T: PartialEq>(values: &[T], max: usize) -> bool {
    values.len() <= max
        && values
            .iter()
            .enumerate()
            .all(|(n, x)| !values[..n].contains(x))
}

impl Scope {
    fn has(&self, c: Capability) -> bool {
        self.capabilities.contains(&c)
    }
    fn require(&self, c: Capability) -> Result<()> {
        self.has(c).then_some(()).ok_or(Error::FORBIDDEN)
    }
    fn validate(&self, db: &Connection, sponsor: &Actor, kind: &str) -> Result<()> {
        use Capability::*;
        let bot = kind == "bot";
        sponsor.require(if bot {
            P::BOTS_MANAGE
        } else {
            P::PLUGINS_MANAGE
        })?;
        let invalid = Error::bad("invalid_extension_scope");
        if !unique(&self.channels, 32)
            || !unique(&self.events, 32)
            || !unique(&self.capabilities, 8)
            || (bot
                && self
                    .capabilities
                    .iter()
                    .any(|c| !matches!(c, ReadText | SendMessages | SendCards)))
            || (bot && self.events.is_empty() && !self.has(SendMessages))
            || (self.has(SendCards) && !self.has(SendMessages))
            || (self.channels.is_empty() && (self.has(SendMessages) || self.has(ReadText)))
        {
            return Err(invalid);
        }
        for name in &self.events {
            if !feed::allowed_event(name) || (feed::channel_event(name) && self.channels.is_empty())
            {
                return Err(invalid);
            }
            sponsor.require(feed::permission(name))?;
        }
        for (c, p) in [
            (Profile, P::USERS_MANAGE),
            (Metadata, P::USERS_MANAGE),
            (Roles, P::ROLES_MANAGE),
            (Cosmetics, P::COSMETICS_GRANT),
        ] {
            if self.has(c) {
                sponsor.require(p)?;
            }
        }
        for key in &self.channels {
            let (number, _, _) = channel(db, key)?;
            let mut required = P::CHANNEL_VIEW;
            if self.has(SendMessages) {
                required |= P::MESSAGES_SEND;
            }
            rights(db, sponsor.id, number)?.require(required)?;
        }
        Ok(())
    }
}

/// A narrow picker for managers without permission to administer channels.
/// No presence, location, announcements or guarded room identifiers.
fn catalogue(db: &Connection, a: &Actor) -> Result<Value> {
    if !a.permissions.intersects(P::PLUGINS_MANAGE | P::BOTS_MANAGE) {
        return Err(Error::FORBIDDEN);
    }
    let mut q = db.prepare(
        "SELECT instance,coalesce(NULLIF(nickname,''),native_name)
        FROM channels WHERE server=1 AND NOT archived AND NOT native_guard ORDER BY channel",
    )?;
    let mut rows = q.query([])?;
    let mut rooms = Vec::new();
    while let Some(row) = rows.next()? {
        let instance: String = row.get(0)?;
        let (id, voice_only, forum) = match channel(db, &instance) {
            Ok(room) => room,
            Err(e) if e.status.is_client_error() => continue,
            Err(e) => return Err(e),
        };
        let p = rights(db, a.id, id)?.permissions;
        if !p.contains(P::CHANNEL_VIEW) {
            continue;
        }
        rooms.push(
            json!({"id":id,"instance":instance,"name":row.get::<_,String>(1)?,
            "mode":if voice_only {"voice_only"}else if forum {"forum"}else {"mixed"},
            "send":!voice_only && p.contains(P::MESSAGES_SEND),
            "moderate":!voice_only && p.contains(P::MESSAGES_MODERATE)}),
        )
    }
    let events = feed::EVENTS
        .iter()
        .filter(|n| a.permissions.contains(feed::permission(n)))
        .collect::<Vec<_>>();
    Ok(json!({"channels":rooms,"events":events}))
}

fn rights(db: &Connection, id: i64, number: u32) -> Result<Actor> {
    policy::resolve(
        db,
        id,
        String::new(),
        &[("server", 1), ("channel", number.into())],
    )
}

fn channel(db: &Connection, key: &str) -> Result<(u32, bool, bool)> {
    Ok(db
        .prepare_cached(
            "SELECT channel,voice_only,forum FROM channels c
        WHERE instance=? AND server=1 AND NOT archived AND NOT native_guard
        AND NOT EXISTS(SELECT 1 FROM channels n WHERE n.channel=c.channel AND n.server=1
        AND NOT n.archived AND n.rowid>c.rowid)",
        )?
        .query_row([key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?)
}

#[derive(Clone)]
pub(crate) struct Principal {
    id: i64,
    sponsor: Actor,
    scope: Scope,
    revision: i64,
    start: i64,
}
impl Principal {
    fn access(&self, db: &Connection, key: &str, required: P) -> Result<u32> {
        if !self.scope.channels.iter().any(|v| v == key) {
            return Err(Error::FORBIDDEN);
        }
        let (number, voice_only, _) = channel(db, key)?;
        if voice_only && required.contains(P::MESSAGES_SEND) {
            return Err(Error::FORBIDDEN);
        }
        let permissions = required | P::CHANNEL_VIEW;
        // Pin to the channel lifetime and apply live overrides to both principals.
        rights(db, self.sponsor.id, number)?.require(permissions)?;
        rights(db, self.id, number)?.require(permissions)?;
        Ok(number)
    }
}

fn load(db: &Connection, id: i64, kind: &str) -> Result<Principal> {
    let (sponsor, scope, revision, start): (i64, String, i64, i64) = db
        .prepare_cached(
            "SELECT e.sponsor,e.scope,e.revision,e.start_cursor FROM extensions e
        JOIN accounts a ON a.id=e.sponsor AND NOT a.disabled
        WHERE e.id=? AND e.kind=? AND e.enabled AND e.removed_at IS NULL",
        )?
        .query_row(params![id, kind], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?;
    let sponsor = policy::resolve(db, sponsor, String::new(), &[])?;
    sponsor.require(if kind == "bot" {
        P::BOTS_MANAGE
    } else {
        P::PLUGINS_MANAGE
    })?;
    Ok(Principal {
        id,
        sponsor,
        scope: serde_json::from_str(&scope)?,
        revision,
        start,
    })
}

fn create(
    db: &Connection,
    now: i64,
    actor: &Actor,
    name: &str,
    scope: &Scope,
    token: Option<(&str, i64)>,
) -> Result<i64> {
    let kind = if token.is_some() { "bot" } else { "wasm" };
    scope.validate(db, actor, kind)?;
    if name.is_empty() || name.trim() != name || !valid_text(name, 32) {
        return Err(Error::bad("invalid_extension_name"));
    }
    if db
        .prepare("SELECT 1 FROM extensions WHERE removed_at IS NULL AND name=? COLLATE NOCASE")?
        .exists([name])?
    {
        return Err(Error::conflict("extension_exists"));
    }
    let count: i64 = db.query_row(
        "SELECT count(*) FROM extensions WHERE removed_at IS NULL AND kind=?",
        [kind],
        |r| r.get(0),
    )?;
    if count >= if kind == "bot" { 64 } else { 12 } {
        return Err(Error::conflict("extension_limit"));
    }
    let id = auth::new_account_id(db)?;
    let internal = format!("!{kind}-{id}");
    let display = if token.is_some() {
        format!("[Bot] {name}")
    } else {
        format!("[应用] {name}")
    };
    db.execute(
        "INSERT INTO accounts(id,username,login,nickname,created_at,disabled)
        VALUES(?1,?2,?2,?3,?4,1)",
        params![id, internal, display, now],
    )?;
    db.execute("INSERT INTO extensions(id,kind,sponsor,name,scope,created_at,start_cursor,token_digest,expires_at)
        VALUES(?,?,?,?,?,?,?,?,?)",params![id,kind,actor.id,name,serde_json::to_string(scope)?,now,
        events::latest(db)?,token.map(|v|v.0),token.map(|v|v.1)])?;
    Ok(id)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Post {
    pub(crate) channel: u32,
    pub(crate) instance: String,
    pub(crate) topic: Option<i64>,
    pub(crate) message: rble_protocol::chat::Send,
    #[serde(skip)]
    reviews: Vec<hooks::Review>,
}
impl Principal {
    fn may_post(&self, db: &Connection, post: &Post) -> Result<Vec<hooks::Review>> {
        self.scope.require(Capability::SendMessages)?;
        if post.message.body.card.is_some() {
            self.scope.require(Capability::SendCards)?;
        }
        if self.access(db, &post.instance, P::MESSAGES_SEND)? != post.channel {
            return Err(Error::conflict("channel_changed"));
        }
        hooks::review_list(db, &post.instance, self.id)
    }

    // Treat application messages like member messages even when they are a
    // side effect of another event. Neither kind can bypass live moderation.
    async fn review(&self, service: &Service, post: Post) -> Result<Post> {
        let author = self.clone();
        let (checks, mut post) = service
            .read(move |db, _| Ok((author.may_post(db, &post)?, post)))
            .await?;
        if !checks.is_empty() {
            hooks::screen(
                service,
                &checks,
                json!({"action":"message.send","member":self.id,
                "channel":post.channel,"instance":post.instance,"text":post.message.body.text,
                "card":post.message.body.card,"application":true}),
            )
            .await?;
        }
        post.reviews = checks;
        Ok(post)
    }

    fn post(&self, db: &Connection, now: i64, post: Post) -> Result<Value> {
        if !hooks::unchanged(&post.reviews, &self.may_post(db, &post)?) {
            return Err(plugins::CHANGED);
        }
        crate::chat::announce(db, now, self.id, post)
    }
    fn tag(&self, db: &Connection, from: i64) -> Result<()> {
        db.execute("INSERT INTO extension_events(cursor,source) SELECT cursor,? FROM outbox WHERE cursor>?",params![self.id,from])?;
        Ok(())
    }
}

fn owned(db: &Connection, a: &Actor, id: i64, kind: &str) -> Result<()> {
    a.require(if kind == "bot" {
        P::BOTS_MANAGE
    } else {
        P::PLUGINS_MANAGE
    })?;
    let creator: i64 = db.query_row(
        "SELECT sponsor FROM extensions WHERE id=? AND kind=? AND removed_at IS NULL",
        params![id, kind],
        |r| r.get(0),
    )?;
    if creator != a.id && !a.owner {
        return Err(Error::FORBIDDEN);
    }
    Ok(())
}

fn audit(db: &Connection, now: i64, who: i64, kind: &str, id: i64) -> Result<()> {
    events::record(db, now, Some(who), kind, id, None, json!({}))
}

fn list(db: &Connection, actor: &Actor, kind: &str) -> Result<Vec<Value>> {
    actor.require(if kind == "bot" {
        P::BOTS_MANAGE
    } else {
        P::PLUGINS_MANAGE
    })?;
    let mut stmt=db.prepare("SELECT id,name,sponsor,scope,enabled,revision,created_at,last_used,expires_at
        FROM extensions WHERE kind=? AND removed_at IS NULL AND (sponsor=? OR ?) ORDER BY name COLLATE NOCASE,id")?;
    let mut rows = stmt.query(params![kind, actor.id, actor.owner])?;
    let mut items = Vec::new();
    while let Some(r) = rows.next()? {
        let scope: Scope = serde_json::from_str(&r.get::<_, String>(3)?)?;
        items.push(json!({"id":r.get::<_,i64>(0)?,"name":r.get::<_,String>(1)?,
            "sponsor":r.get::<_,i64>(2)?,"scope":scope,"enabled":r.get::<_,bool>(4)?,
            "revision":r.get::<_,i64>(5)?,"created_at":r.get::<_,i64>(6)?,
            "last_used":r.get::<_,Option<i64>>(7)?,"expires_at":r.get::<_,Option<i64>>(8)?}));
    }
    Ok(items)
}
