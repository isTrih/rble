//! Community admins can announce an already published release. Only the
//! offline signing workflow can change what an installation is offered.
use crate::{
    Error, Result, Service,
    api::{Bearer, Input},
    auth, db, events,
    policy::{Actor, Permissions},
    security::random_key,
};
use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};
use rble_protocol::release::{self, Channel, Manifest, Verified};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

const CHANGED: Error = Error::conflict("release_changed");
const UNAVAILABLE: Error = Error::new(StatusCode::BAD_GATEWAY, "release_unavailable");
const INVALID: Error = Error::bad("invalid_release");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    channel: Channel,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Publish {
    channel: Channel,
    expected_revision: i64,
    digest: String,
}

pub fn routes() -> Router<Service> {
    Router::new()
        .route(
            "/admin/releases",
            get(|State(s): State<Service>, k: Bearer| async move {
                s.view(k, |db, _, a| catalog(db, a)).await
            })
            .put(announce),
        )
        .route("/admin/releases/preview", post(preview))
}

fn catalog(db: &Connection, a: &Actor) -> Result<Value> {
    a.require(Permissions::RELEASE_PUBLISH)?;
    let mut query = db.prepare_cached(
        "SELECT revision,actor,published_at,digest,signature,manifest FROM release_revisions
         WHERE revision IN (SELECT max(revision) FROM release_revisions GROUP BY channel)
         ORDER BY revision DESC",
    )?;
    let mut rows = query.query([])?;
    let mut items = Vec::new();
    while let Some(row) = rows.next()? {
        let m: Manifest =
            serde_json::from_str(&row.get::<_, String>(5)?).map_err(|_| Error::STORAGE)?;
        items.push(
            json!({"revision":row.get::<_,i64>(0)?,"actor":row.get::<_,i64>(1)?,
            "published_at":row.get::<_,i64>(2)?,"digest":row.get::<_,String>(3)?,
            "signature":row.get::<_,String>(4)?,"manifest":m}),
        );
    }
    let mut query=db.prepare_cached(
        "SELECT revision,channel,actor,published_at,digest FROM release_revisions ORDER BY revision DESC LIMIT 30")?;
    let history=query.query_map([],|r|Ok(json!({"revision":r.get::<_,i64>(0)?,"channel":r.get::<_,String>(1)?,
        "actor":r.get::<_,i64>(2)?,"published_at":r.get::<_,i64>(3)?,"digest":r.get::<_,String>(4)?})))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"items":items,"history":history}))
}

// Authenticate before outbound I/O. No credentials, identifiers, redirects,
// configurable hosts or installer bytes. Never wait for S3 inside SQLite.
async fn pull(s: &Service, k: &Bearer, channel: Channel) -> Result<Verified> {
    let key = k.0.clone();
    let unmetered = s.unmetered_members;
    s.read(move |db, t| {
        auth::member(db, t, &key, unmetered)?.require(Permissions::RELEASE_PUBLISH)
    })
    .await?;
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let _slot = SLOTS.try_acquire().map_err(|_| Error::BUSY)?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .https_only(true)
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| UNAVAILABLE)?;
    let mut response = client
        .get(channel.url())
        .send()
        .await
        .map_err(|_| UNAVAILABLE)?;
    if response.status() != 200 {
        return Err(UNAVAILABLE);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| UNAVAILABLE)? {
        if bytes.len() + chunk.len() > release::MAX_INDEX {
            return Err(INVALID);
        }
        bytes.extend_from_slice(&chunk);
    }
    release::official(&bytes, channel, db::now() as u64).map_err(|_| INVALID)
}

fn inspect(db: &Connection, t: i64, a: &Actor, next: &Verified) -> Result<(i64, bool)> {
    a.require(Permissions::RELEASE_PUBLISH)?;
    let m = &next.manifest;
    if m.expires <= t as u64 {
        return Err(INVALID);
    }
    let previous=db.query_row(
        "SELECT revision,digest,manifest FROM release_revisions WHERE channel=? ORDER BY revision DESC LIMIT 1",
        [m.channel.name()],|r| Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))
    ).optional()?;
    let Some((revision, digest, raw)) = previous else {
        return Ok((0, true));
    };
    if next.digest == digest {
        return Ok((revision, false));
    }
    let old = serde_json::from_str(&raw).map_err(|_| Error::STORAGE)?;
    if !m.follows(&old) {
        return Err(CHANGED);
    }
    Ok((revision, true))
}

async fn preview(
    State(s): State<Service>,
    k: Bearer,
    Input(p): Input<Preview>,
) -> Result<Json<Value>> {
    let next = pull(&s, &k, p.channel).await?;
    s.view(k, move |db, t, a| {
        let (revision, changed) = inspect(db, t, a, &next)?;
        Ok(
            json!({"expected_revision":revision,"changed":changed,"manifest":next.manifest,
            "signature":next.signature,"digest":next.digest}),
        )
    })
    .await
}

async fn announce(
    State(s): State<Service>,
    k: Bearer,
    Input(p): Input<Publish>,
) -> Result<Json<Value>> {
    if p.expected_revision < 0
        || p.digest.len() != 64
        || !p
            .digest
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(INVALID);
    }
    let next = pull(&s, &k, p.channel).await?;
    s.edit(k, move |db, t, a| save(db, t, a, p, next)).await
}

fn save(db: &Connection, t: i64, a: &Actor, p: Publish, next: Verified) -> Result<Value> {
    let (rev, changed) = inspect(db, t, a, &next)?;
    if rev != p.expected_revision
        || !changed
        || p.channel != next.manifest.channel
        || next.digest != p.digest
    {
        return Err(CHANGED);
    }
    db.execute("INSERT INTO release_revisions(channel,published_at,actor,manifest,digest,signature) VALUES(?,?,?,?,?,?)",
        params![p.channel.name(),t,a.id,serde_json::to_string(&next.manifest)?,next.digest,next.signature])?;
    let revision = db.last_insert_rowid();
    events::record(
        db,
        t,
        Some(a.id),
        "release.published",
        revision,
        None,
        json!({"channel":p.channel,"digest":next.digest}),
    )?;
    db.execute(
        "INSERT INTO outbox(event_id,type,occurred_at,aggregate_type,aggregate_id,
        aggregate_revision,request_id,payload) VALUES (?,'release.changed',?,'release',1,?,?,?)",
        params![
            random_key(),
            t,
            revision,
            random_key(),
            json!({"channel":p.channel}).to_string()
        ],
    )?;
    catalog(db, a)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Startup;

    #[tokio::test]
    async fn revisions_recheck_access_prevent_replay_and_emit_only_a_public_hint() {
        let dir = tempfile::tempdir().unwrap();
        let service = Service::open(
            &dir.path().join("registry.sqlite"),
            &dir.path().join("private"),
            Startup::Initialize,
            None,
        )
        .unwrap();
        service.write(|db,t|{
            let actor=Actor{unmetered:false,id:1_000_000_001,session:String::new(),permissions:Permissions::RELEASE_PUBLISH,priority:2,owner:false};
            db.execute("INSERT INTO accounts(id,username,login,nickname,created_at) VALUES(?,'Release','release','Release',?)",params![actor.id,t])?;
            let viewer=Actor{permissions:Permissions::empty(),..actor.clone()};
            // Test the transaction after signature verification. No secret or
            // live S3 dependency needed to exercise competing administrators.
            let document=|issued:u64,c:&str| Verified{
                manifest: Manifest{schema:3,channel:Channel::Preview,issued,expires:issued+60,packages:vec![]},
                digest:c.repeat(64),signature:"s".repeat(86),
            };
            let request=|expected_revision,c:&str| Publish{channel:Channel::Preview,expected_revision,digest:c.repeat(64)};
            let now=t as u64;
            assert!(actor.can_administer());
            assert!(catalog(db,&viewer).is_err());
            assert_eq!(save(db,t,&viewer,request(0,"a"),document(now,"a")).unwrap_err().code,"forbidden");
            assert!(save(db,t,&actor,request(0,"b"),document(now,"a")).is_err());
            assert!(save(db,t+60,&actor,request(0,"a"),document(now,"a")).is_err());
            let result=save(db,t,&actor,request(0,"a"),document(now,"a"))?;
            assert_eq!(result["items"][0]["revision"],1);
            assert_eq!(inspect(db,t,&actor,&document(now,"a"))?,(1,false));
            assert!(save(db,t,&actor,request(0,"b"),document(now+1,"b")).is_err());
            assert!(save(db,t,&actor,request(1,"b"),document(now-1,"b")).is_err());
            let result=save(db,t,&actor,request(1,"b"),document(now+1,"b"))?;
            assert_eq!(result["items"][0]["revision"],2);
            assert_eq!(result["history"].as_array().unwrap().len(),2);
            let (notices,_)=events::visible(db,&viewer,t,0)?;
            assert_eq!(notices.len(),2);
            assert_eq!(notices[1]["type"],"release.changed");
            assert_eq!(notices[1]["payload"],json!({"channel":"preview"}));
            assert!(notices[1].get("actor").is_none());
            assert_eq!(db.query_row("SELECT count(*) FROM audit_log WHERE action='release.published'",[],|r|r.get::<_,i64>(0))?,2);
            Ok(())
        }).await.unwrap();
    }
}
