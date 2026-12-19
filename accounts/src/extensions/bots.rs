use super::{P, Post, Principal, Runtime, Scope};
use crate::{
    Error, Result, Service,
    api::{Bearer, Input},
    events,
    security::{digest, random_key, valid_key},
};
use axum::{
    Json, Router,
    extract::{FromRequestParts, Path, Query, State, ws::WebSocketUpgrade},
    http::{header, request::Parts},
    response::Response,
    routing::{delete, get, post},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    name: String,
    scope: Scope,
    valid_days: u16,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rotate {
    revision: i64,
    valid_days: u16,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resume {
    cursor: Option<i64>,
}

struct Bot(String);
impl<S: Send + Sync> FromRequestParts<S> for Bot {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self> {
        let mut values = parts.headers.get_all(header::AUTHORIZATION).iter();
        let token = values
            .next()
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("Bearer"))
            .and_then(|(_, v)| v.strip_prefix("rble_bot_"))
            .filter(|v| valid_key(v))
            .ok_or(Error::UNAUTHORIZED)?;
        if values.next().is_some() || parts.headers.contains_key(header::SEC_WEBSOCKET_PROTOCOL) {
            return Err(Error::UNAUTHORIZED);
        }
        Ok(Bot(digest(token)))
    }
}
fn token(now: i64, days: u16) -> Result<(String, String, i64)> {
    if !(1..=365).contains(&days) {
        return Err(Error::bad("invalid_expiry"));
    }
    let bytes = random_key();
    let hash = digest(&bytes);
    Ok((
        format!("rble_bot_{bytes}"),
        hash,
        now + i64::from(days) * 86400,
    ))
}
pub(crate) fn authorize(db: &Connection, now: i64, key: &str) -> Result<Principal> {
    let id = db
        .prepare_cached(
            "SELECT id FROM extensions WHERE token_digest=? AND kind='bot'
        AND enabled AND expires_at>?",
        )?
        .query_row(params![key, now], |r| r.get(0))
        .optional()?
        .ok_or(Error::UNAUTHORIZED)?;
    super::load(db, id, "bot").map_err(|e| {
        if e.status.is_client_error() {
            Error::UNAUTHORIZED
        } else {
            e
        }
    })
}
fn use_bot(db: &Connection, now: i64, rt: &Runtime, key: &str) -> Result<Principal> {
    let p = authorize(db, now, key)?;
    rt.limits.take(format!("bot:{}", p.id), 120)?;
    db.execute(
        "UPDATE extensions SET last_used=?1 WHERE id=?2 AND coalesce(last_used,0)<=?1-60",
        params![now, p.id],
    )?;
    Ok(p)
}

pub(super) fn routes() -> Router<Service> {
    Router::new()
        .route("/admin/bots",get(|State(s):State<Service>,k:Bearer|async move{
            s.view(k,|d,_,a|Ok(json!({"items":super::list(d,a,"bot")?}))).await
        }).post(|State(s):State<Service>,k:Bearer,Input(i):Input<Create>|async move{
            s.edit(k,move|d,t,a|{
                a.require(P::BOTS_MANAGE)?;
                let (token,hash,expiry)=token(t,i.valid_days)?;
                let id=super::create(d,t,a,&i.name,&i.scope,Some((&hash,expiry)))?;
                super::audit(d,t,a.id,"bot.created",id)?;
                Ok(json!({"id":id,"revision":1,"token":token,"expires_at":expiry}))
            }).await
        }))
        .route("/admin/bots/{id}/rotate",post(|State(s):State<Service>,k:Bearer,Path(id):Path<i64>,Input(i):Input<Rotate>|async move{
            s.edit(k,move|d,t,a|{
                super::owned(d,a,id,"bot")?;
                let (token,hash,expiry)=token(t,i.valid_days)?;
                if d.execute("UPDATE extensions SET token_digest=?,expires_at=?,revision=revision+1,
                    last_used=NULL,start_cursor=? WHERE id=? AND revision=? AND enabled",
                    params![hash,expiry,events::latest(d)?,id,i.revision])?!=1 {
                    return Err(Error::conflict("stale_extension"))
                }
                super::audit(d,t,a.id,"bot.rotated",id)?;
                Ok(json!({"id":id,"revision":i.revision+1,"token":token,"expires_at":expiry}))
            }).await
        }))
        .route("/admin/bots/{id}",delete(|State(s):State<Service>,k:Bearer,Path(id):Path<i64>|async move{
            s.edit(k,move|d,t,a|{
                super::owned(d,a,id,"bot")?;
                d.execute("UPDATE extensions SET token_digest=NULL,expires_at=NULL,removed_at=?,enabled=0,revision=revision+1
                    WHERE id=?",params![t,id])?;
                super::audit(d,t,a.id,"bot.revoked",id)?;
                Ok(json!({"ok":true}))
            }).await
        }))
        .route("/bot/me",get(|State(s):State<Service>,Bot(key):Bot|async move{
            let runtime=s.extensions.clone();
            s.write(move|d,t|{
                let p=use_bot(d,t,&runtime,&key)?;
                Ok(Json(json!({"id":p.id,"revision":p.revision,"scope":p.scope,"cursor":events::latest(d)?})))
            }).await
        }))
        .route("/bot/messages",post(|State(s):State<Service>,Bot(key):Bot,Input(i):Input<Post>|async move{
            let runtime=s.extensions.clone();
            let auth=key.clone();
            let p=s.write(move|d,t|use_bot(d,t,&runtime,&auth)).await?;
            let reviewed=p.review(&s,i).await?;
            s.write(move|d,t|{
                let current=authorize(d,t,&key)?;
                let before=events::latest(d)?;
                let result=current.post(d,t,reviewed)?;
                p.tag(d,before)?;
                Ok(Json(result))
            }).await
        }))
        .route("/bot/events",get(|State(s):State<Service>,Bot(key):Bot,Query(query):Query<Resume>|async move{
            let runtime=s.extensions.clone();
            s.write(move|d,t|{
                let p=use_bot(d,t,&runtime,&key)?;
                let (items,cursor)=super::batch(d,&p,query.cursor.unwrap_or(p.start),32)?;
                Ok(Json(json!({"items":items,"cursor":cursor,"more":cursor<events::latest(d)?})))
            }).await
        }))
        .route("/bot/ws",get(upgrade))
}

async fn upgrade(
    State(s): State<Service>,
    Bot(key): Bot,
    Query(query): Query<Resume>,
    ws: WebSocketUpgrade,
) -> Result<Response> {
    let runtime = s.extensions.clone();
    let (id, key, cursor) = s
        .write(move |db, now| {
            let bot = use_bot(db, now, &runtime, &key)?;
            let latest = events::latest(db)?;
            let cursor = query.cursor.unwrap_or(latest);
            if !(0..=latest).contains(&cursor) {
                return Err(Error::bad("invalid_cursor"));
            }
            Ok((bot.id, key, cursor.max(bot.start)))
        })
        .await?;
    Ok(ws
        .max_frame_size(4096)
        .max_message_size(4096)
        .on_upgrade(move |sock| crate::ws::stream(s, sock, id, key, cursor, true)))
}
