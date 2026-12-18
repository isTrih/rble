use crate::{
    Error, Result, Service,
    api::Bearer,
    auth, events,
    security::{digest, random_key, valid_key},
};
use axum::{
    Json,
    extract::{
        Query, State,
        ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, header},
    response::Response,
};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::{Duration, Instant, MissedTickBehavior, interval, timeout};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resume {
    cursor: Option<i64>,
}

fn origin(headers: &HeaderMap) -> Result<String> {
    // protect() already checked this exact origin against the HTTPS allowlist.
    headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(String::from)
        .ok_or(Error::FORBIDDEN)
}

/// Browser clients cannot set Authorization on WebSocket. Issue a separate
/// single-use value so no long-lived credentials appear in URLs or protocols.
pub async fn ticket(
    State(s): State<Service>,
    Bearer(key): Bearer,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let origin = origin(&headers)?;
    s.write(move |db,now| {
        let actor=auth::authenticate(db,now,&key)?;
        let raw=random_key();
        db.execute("INSERT INTO ws_tickets(digest,session_id,origin,expires_at) VALUES(?,?,?,?)
            ON CONFLICT(session_id) DO UPDATE SET digest=excluded.digest,origin=excluded.origin,expires_at=excluded.expires_at",
            params![digest(&raw),actor.session,origin,now+20])?;
        Ok(Json(json!({"ticket":raw,"expires_at":now+20})))
    }).await
}

enum Credential {
    Native(String),
    Web { hash: String, origin: String },
}
fn credential(headers: &HeaderMap) -> Result<Credential> {
    let mut protocols = headers.get_all(header::SEC_WEBSOCKET_PROTOCOL).iter();
    let Some(offered) = protocols.next() else {
        return Ok(Credential::Native(Bearer::parse(headers)?.0));
    };
    if headers.contains_key(header::AUTHORIZATION) || protocols.next().is_some() {
        return Err(Error::UNAUTHORIZED);
    }
    let mut values = offered
        .to_str()
        .map_err(|_| Error::UNAUTHORIZED)?
        .split(',')
        .map(str::trim);
    if values.next() != Some("rble.v1") {
        return Err(Error::UNAUTHORIZED);
    }
    let ticket = values
        .next()
        .and_then(|v| v.strip_prefix("rble.ticket."))
        .filter(|v| valid_key(v))
        .ok_or(Error::UNAUTHORIZED)?;
    if values.next().is_some() {
        return Err(Error::UNAUTHORIZED);
    }
    Ok(Credential::Web {
        hash: digest(ticket),
        origin: origin(headers)?,
    })
}

pub async fn upgrade(
    State(s): State<Service>,
    crate::api::Peer(ip): crate::api::Peer,
    headers: HeaderMap,
    Query(resume): Query<Resume>,
    ws: WebSocketUpgrade,
) -> Result<Response> {
    let credential = credential(&headers)?;
    let ws = if matches!(credential, Credential::Web { .. }) {
        ws.protocols(["rble.v1"])
    } else {
        ws
    };
    let access = s.locate(ip, "ws");
    let (id, key, cursor) = s
        .write(move |db, now| {
            let hash=match credential {
                Credential::Native(hash)=>hash,
                Credential::Web{hash,origin}=>{
                    let sid:String=db.query_row("DELETE FROM ws_tickets WHERE digest=? AND origin=? AND expires_at>? RETURNING session_id",
                        params![hash,origin,now],|r|r.get(0)).optional()?.ok_or(Error::UNAUTHORIZED)?;
                    db.query_row("SELECT digest FROM sessions WHERE id=?",[sid],|r|r.get(0))?
                }
            };
            let actor = auth::authenticate(db, now, &hash)?;
            let latest=events::latest(db)?;
            let cursor=resume.cursor.unwrap_or(latest);
            if !(0..=latest).contains(&cursor) {return Err(Error::bad("invalid_cursor"));}
            let device: String = db.query_row(
                "SELECT device_id FROM sessions WHERE id=?",
                [actor.session],
                |r| r.get(0),
            )?;
            access.record(db, now, actor.id, Some(&device))?;
            Ok((actor.id, hash, cursor))
        })
        .await?;
    Ok(ws
        .max_frame_size(4096)
        .max_message_size(4096)
        .on_upgrade(move |sock| stream(s, sock, id, key, cursor)))
}
struct Presence(Service, i64);
impl Drop for Presence {
    fn drop(&mut self) {
        if let Ok(mut all) = self.0.online.lock()
            && let Some(n) = all.get_mut(&self.1)
        {
            *n -= 1;
            if *n == 0 {
                all.remove(&self.1);
            }
        }
    }
}
async fn send(sock: &mut WebSocket, msg: Message) -> bool {
    matches!(
        timeout(Duration::from_secs(2), sock.send(msg)).await,
        Ok(Ok(()))
    )
}
async fn stream(s: Service, mut sock: WebSocket, id: i64, key: String, mut cursor: i64) {
    if let Ok(mut all) = s.online.lock() {
        let count = all.entry(id).or_default();
        if *count >= 16 {
            return;
        }
        *count += 1;
    } else {
        return;
    }
    let _presence = Presence(s.clone(), id);
    let mut changes = s.changes.subscribe();
    if !send(
        &mut sock,
        Message::Text(json!({"type":"ready","cursor":cursor}).to_string().into()),
    )
    .await
    {
        return;
    }
    let mut check = interval(Duration::from_secs(2));
    check.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut ping = interval(Duration::from_secs(25));
    ping.tick().await;
    let mut last = Instant::now();
    loop {
        tokio::select! {
            message=sock.recv()=>match message{
                Some(Ok(Message::Pong(_)|Message::Ping(_)))=>{last=Instant::now();continue},
                _=>break,
            },
            _=ping.tick()=>{
                if last.elapsed()>Duration::from_secs(65) || !send(&mut sock,Message::Ping(Default::default())).await {break}
            },
            _=check.tick()=>{},
            result=changes.changed()=>if result.is_err(){break}
        }
        loop {
            let hash = key.clone();
            let page = s
                .read(move |db, now| {
                    let actor = auth::authenticate(db, now, &hash)?;
                    let latest = events::latest(db)?;
                    let batch = if latest > cursor {
                        events::visible(db, &actor, now, cursor)?
                    } else {
                        Vec::new()
                    };
                    Ok((batch, latest))
                })
                .await;
            let (batch, latest) = match page {
                Ok(page) => page,
                Err(e) => {
                    let (code, reason) = if e.status.is_server_error() {
                        (1013, "temporarily unavailable")
                    } else {
                        (4001, "authentication expired")
                    };
                    send(
                        &mut sock,
                        Message::Close(Some(CloseFrame {
                            code,
                            reason: reason.into(),
                        })),
                    )
                    .await;
                    return;
                }
            };
            let full = batch.len() == 64;
            for event in batch {
                cursor = event["cursor"].as_i64().expect("event cursor");
                if !send(&mut sock, Message::Text(event.to_string().into())).await {
                    return;
                }
            }
            if !full {
                cursor = latest;
                break;
            }
        }
    }
}
