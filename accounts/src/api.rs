use crate::{
    Error, Result, Service, auth, chat, config, cosmetics as gear, directory,
    policy::{self, Actor},
    security::{Limits, digest, valid_key},
    users::{self, Page},
    voice, ws,
};
use axum::{
    Extension, Json, Router,
    body::Body,
    extract::{
        ConnectInfo, DefaultBodyLimit, FromRequest, FromRequestParts, MatchedPath, Path, Query,
        Request, State,
    },
    http::{HeaderMap, HeaderValue, Method, StatusCode, header, request::Parts},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, patch, post, put},
};
use rusqlite::Connection;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tower_http::cors::CorsLayer;

pub(crate) struct Bearer(pub String);
pub(crate) struct Peer(pub Option<std::net::IpAddr>);
impl<S: Send + Sync> FromRequestParts<S> for Peer {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self> {
        // Deliberately ignore client-controlled forwarding headers.
        Ok(Self(
            parts
                .extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|v| v.0.ip()),
        ))
    }
}
impl<S: Send + Sync> FromRequestParts<S> for Bearer {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self> {
        Self::parse(&parts.headers)
    }
}
impl Bearer {
    pub(crate) fn parse(headers: &HeaderMap) -> Result<Self> {
        let mut values = headers.get_all(header::AUTHORIZATION).iter();
        let raw = values
            .next()
            .and_then(|s| s.to_str().ok())
            .and_then(|s| s.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("Bearer"))
            .map(|(_, token)| token)
            .filter(|v| valid_key(v))
            .ok_or(Error::UNAUTHORIZED)?;
        if values.next().is_some() {
            return Err(Error::UNAUTHORIZED);
        }
        Ok(Self(digest(raw)))
    }
}
pub(crate) struct Input<T>(pub T);
impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for Input<T> {
    type Rejection = Error;
    async fn from_request(req: Request, state: &S) -> Result<Self> {
        Json::<T>::from_request(req, state)
            .await
            .map(|x| Self(x.0))
            .map_err(|e| match e.status() {
                StatusCode::PAYLOAD_TOO_LARGE => Error::new(e.status(), "too_large"),
                StatusCode::UNSUPPORTED_MEDIA_TYPE => Error::new(e.status(), "json_required"),
                _ => Error::bad("invalid_input"),
            })
    }
}

type DbResult = Result<Json<Value>>;
impl Service {
    pub(crate) async fn view(
        &self,
        key: Bearer,
        f: impl FnOnce(&Connection, i64, &Actor) -> Result<Value> + Send + 'static,
    ) -> DbResult {
        let unmetered = self.unmetered_members;
        self.read(move |db, t| f(db, t, &auth::member(db, t, &key.0, unmetered)?))
            .await
            .map(Json)
    }
    pub(crate) async fn edit(
        &self,
        key: Bearer,
        f: impl FnOnce(&Connection, i64, &Actor) -> Result<Value> + Send + 'static,
    ) -> DbResult {
        let unmetered = self.unmetered_members;
        self.write(move |db, t| f(db, t, &auth::member(db, t, &key.0, unmetered)?))
            .await
            .map(Json)
    }
}

struct Gate {
    origins: Vec<HeaderValue>,
    limits: Limits,
    private: Option<Service>,
}
impl Gate {
    async fn admit(&self, req: &Parts) -> Result<()> {
        let mut origin = req.headers.get_all(header::ORIGIN).iter();
        if origin.next().is_some_and(|v| !self.origins.contains(v)) || origin.next().is_some() {
            return Err(Error::FORBIDDEN);
        }
        let route = req
            .extensions
            .get::<MatchedPath>()
            .map(MatchedPath::as_str)
            .unwrap_or("");
        // Public and password operations are always protected. A forged,
        // expired, revoked, or disabled account never earns an exemption.
        let sensitive = matches!(
            route,
            "/api/v1/login" | "/api/v1/register" | "/api/v1/reset" | "/api/v1/password"
        );
        if let Some(service) = &self.private
            && !sensitive
            && route.starts_with("/api/v1/")
            && route != "/api/v1/session/resume"
            && let Ok(credential) = if route == "/api/v1/ws" {
                ws::credential(&req.headers)
            } else {
                Bearer::parse(&req.headers).map(|k| ws::Credential::Native(k.0))
            }
        {
            let valid = service
                .read(move |db, now| {
                    let digest = credential.resolve(db, now, false)?;
                    auth::session(db, now, &digest).map(|_| ())
                })
                .await;
            match valid {
                Ok(()) => return Ok(()),
                Err(e) if e.status == StatusCode::UNAUTHORIZED => {}
                Err(e) => return Err(e),
            }
        }
        let ip = req
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|v| v.0.ip().to_canonical().to_string())
            .unwrap_or_default();
        // A single permitted 256 MiB file needs 256 independent range
        // grants. Never charge these to the same bucket as a voice ticket,
        // sign-in, or chat. Match the router's exact templates, not a prefix
        // or any caller-controlled ID. Every range still goes through auth.
        if req.method == Method::GET
            && matches!(
                route,
                "/api/v1/files/{id}/download" | "/api/v1/media/{id}/parts/{kind}"
            )
        {
            self.limits.take(format!("parts:{ip}"), 2048)?;
        } else {
            self.limits.take(ip.clone(), 240)?;
        }
        if sensitive {
            self.limits.take(format!("{ip}{route}"), 15)?;
        }
        Ok(())
    }
}

async fn protect(State(gate): State<Arc<Gate>>, req: Request<Body>, next: Next) -> Response {
    let (parts, body) = req.into_parts();
    let mut response = match gate.admit(&parts).await {
        Ok(()) => next.run(Request::from_parts(parts, body)).await,
        Err(e) => e.into_response(),
    };
    // Axum extractor failures can include request data in plain text.
    let status = response.status();
    if status.is_client_error()
        && !response
            .headers()
            .get(header::CONTENT_TYPE)
            .is_some_and(|h| h == "application/json")
    {
        let code = match status {
            StatusCode::METHOD_NOT_ALLOWED => "method_not_allowed",
            StatusCode::REQUEST_TIMEOUT => "timeout",
            _ => "invalid_input",
        };
        response.headers_mut().remove(header::CONTENT_LENGTH);
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        *response.body_mut() = Body::from(json!({"error":code}).to_string());
    }
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers
        .entry(header::CONTENT_SECURITY_POLICY)
        .or_insert(HeaderValue::from_static(
            "default-src 'none'; frame-ancestors 'none'",
        ));
    response
}
async fn register(
    State(s): State<Service>,
    Peer(ip): Peer,
    Input(i): Input<auth::Register>,
) -> Result<(StatusCode, Json<Value>)> {
    Ok((
        StatusCode::CREATED,
        Json(s.register(i, s.locate(ip, "register")).await?),
    ))
}
#[derive(Clone)]
struct ConsoleOrigin(Option<HeaderValue>);

async fn login(
    State(s): State<Service>,
    Extension(ConsoleOrigin(console)): Extension<ConsoleOrigin>,
    Peer(ip): Peer,
    headers: HeaderMap,
    Input(i): Input<auth::Login>,
) -> DbResult {
    if i.admin_console && (console.is_none() || headers.get(header::ORIGIN) != console.as_ref()) {
        return Err(Error::FORBIDDEN);
    }
    s.login(i, s.locate(ip, "login")).await.map(Json)
}
async fn password(
    State(s): State<Service>,
    Bearer(k): Bearer,
    Input(i): Input<auth::Change>,
) -> DbResult {
    s.change(k, i).await.map(Json)
}
async fn reset(State(s): State<Service>, Input(i): Input<auth::Reset>) -> DbResult {
    s.reset(i).await.map(Json)
}
async fn me(State(s): State<Service>, k: Bearer) -> DbResult {
    s.view(k, |db, t, a| Ok(json!({"user":users::profile(db,t,a)?})))
        .await
}
async fn client_config(
    State(s): State<Service>,
    key: Bearer,
    headers: HeaderMap,
) -> Result<Response> {
    let snapshot = s.configured_snapshot(key, None).await?.snapshot;
    let tag = format!(r#""{}""#, snapshot.checksum);
    let matches = headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .any(|v| v.strip_prefix("W/").unwrap_or(v) == tag);
    let mut response = if matches {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        Json(snapshot).into_response()
    };
    response.headers_mut().insert(
        header::ETAG,
        HeaderValue::from_str(&tag).map_err(|_| Error::INTERNAL)?,
    );
    Ok(response)
}
async fn list_users(State(s): State<Service>, k: Bearer, Query(page): Query<Page>) -> DbResult {
    let online = s.online.clone();
    let voice = s.voice_heartbeat.clone();
    s.view(k, move |db, t, a| {
        users::list_users(
            db,
            t,
            a,
            &page,
            &online.lock().map_err(|_| Error::INTERNAL)?.clone(),
            voice.load(std::sync::atomic::Ordering::Relaxed) > t - 10,
        )
    })
    .await
}
// A read-only aggregate. Never return process arguments, absolute paths,
// endpoint URLs, IP addresses, session IDs or provider credentials.
async fn status(State(s): State<Service>, k: Bearer) -> DbResult {
    let service = s.clone();
    s.view(k,move|db, t, actor| {
        actor.require(crate::Permissions::STATUS_VIEW)?;
        let heartbeat = service.voice_heartbeat.load(std::sync::atomic::Ordering::Relaxed);
        let voice = heartbeat > t - 10;
        let online = service.online.lock().map_err(|_| Error::INTERNAL)?.len();
        let (members, connected, channels, forums, pending) = db.query_row(
            "SELECT (SELECT count(*) FROM accounts WHERE NOT disabled),
                (SELECT count(DISTINCT account) FROM voice_sessions WHERE joined_at IS NOT NULL AND last_seen>?1),
                (SELECT count(*) FROM channels WHERE server=1 AND NOT archived AND NOT forum),
                (SELECT count(*) FROM channels WHERE server=1 AND NOT archived AND forum),
                (SELECT count(*) FROM channel_jobs WHERE state='pending')",
            [t-8],
            |r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?))
        )?;
        let schema:i64=db.pragma_query_value(None,"user_version",|row|row.get(0))?;
        Ok(json!({
            "observed_at":t,"uptime_seconds":service.started.elapsed().as_secs(),
            "schema":schema,"version":env!("CARGO_PKG_VERSION"),
            "voice_online":voice,"voice_members":voice.then_some(connected),
            "members":members,"messaging_members":online,"voice_channels":channels,
            "forums":forums,"pending_jobs":pending,"media_configured":service.media_enabled(),
            "region_version":service.region_version()
        }))
    }).await
}

async fn admin(State(s): State<Service>, k: Bearer) -> DbResult {
    let online = s.online.clone();
    let voice = s.voice_heartbeat.clone();
    s.view(k, move |db, t, a| {
        let p = Page::default();
        let mut result = users::list_users(
            db,
            t,
            a,
            &p,
            &online.lock().map_err(|_| Error::INTERNAL)?.clone(),
            voice.load(std::sync::atomic::Ordering::Relaxed) > t - 10,
        )?;
        result["invites"] = users::list_invites(db, a, &p)?["invites"].take();
        result["audit"] = users::audit(db, a, &p)?["audit"].take();
        Ok(result)
    })
    .await
}

type App = State<Service>;
pub fn router(service: Service, origins: Vec<HeaderValue>) -> Router {
    router_with_admin(service, origins, None)
}
pub fn router_with_admin(
    service: Service,
    mut origins: Vec<HeaderValue>,
    console: Option<HeaderValue>,
) -> Router {
    let root = if let Some(origin) = console.clone() {
        if !origins.contains(&origin) {
            origins.push(origin);
        }
        crate::console::routes()
    } else {
        Router::new()
    };
    let cors = CorsLayer::new()
        .allow_origin(origins.clone())
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PATCH,
            Method::PUT,
            Method::DELETE,
        ])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            header::IF_NONE_MATCH,
        ])
        .expose_headers([header::ETAG]);
    let routes=Router::new()
        .merge(crate::extensions::routes())
        .merge(crate::releases::routes())
        .route("/register",post(register))
        .route("/media",get(|State(s):App,k:Bearer|async move{
            let service=s.clone();
            s.view(k,move|d,t,a|service.media_status(d,t,a)).await}))
        .route("/files",get(|State(s):App,k:Bearer,Query(q):Query<crate::media::files::Browse>|async move{
            let storage=s.media.clone();
            s.view(k,move|d,t,a|crate::media::files::list(d,t,a,q,storage.as_deref())).await}))
        .route("/files/uploads",post(|State(s):App,Bearer(hash):Bearer,Input(i):Input<rble_protocol::media::FileRequest>|async move{
            let input=rble_protocol::media::Upload{purpose:rble_protocol::media::Purpose::File,channel:Some(i.instance),primary:i.primary,variant:None};
            s.prepare_media(hash,input,Some(i.name),true).await.map(Json)}))
        .route("/files/uploads/{id}",delete(|State(s):App,k:Bearer,Path(id):Path<i64>|async move{
            s.edit(k,move|d,t,a|crate::media::files::cancel(d,t,a,id)).await}))
        .route("/files/{id}",delete(|State(s):App,k:Bearer,Path(id):Path<i64>|async move{
            s.edit(k,move|d,t,a|crate::media::files::remove(d,t,a,id)).await}))
        .route("/files/{id}/download",get(|State(s):App,k:Bearer,Path(id):Path<i64>,Query(q):Query<crate::media::files::Part>|async move{
            let storage=s.media.clone();
            s.view(k,move|d,t,a|crate::media::files::download(d,t,a,id,q,storage.as_deref())).await}))
        .route("/media/prepare",post(|State(s):App,Bearer(hash):Bearer,Input(i):Input<rble_protocol::media::Upload>|async move{
            s.prepare_media(hash,i,None,true).await.map(Json)}))
        .route("/media/{id}/parts/{kind}",get(|State(s):App,Bearer(hash):Bearer,Path((id,kind)):Path<(i64,String)>,Query(q):Query<crate::media::files::Part>|async move{
            s.read_part(hash,id,kind,q.offset).await.map(Json)}))
        .route("/media/uploads",post(|State(s):App,Bearer(hash):Bearer,Input(i):Input<rble_protocol::media::Upload>|async move{
            s.request_media(hash,i).await.map(|v|(StatusCode::CREATED,Json(v)))}))
        .route("/media/uploads/{id}/confirm",post(|State(s):App,Bearer(hash):Bearer,Path(id):Path<i64>|async move{
            s.confirm_media(hash,id).await.map(Json)}))
        .route("/media/{id}",get(|State(s):App,Bearer(hash):Bearer,Path(id):Path<i64>|async move{
            s.read_media(hash,id).await.map(Json)}))
        .route("/admin/media",get(|State(s):App,k:Bearer,Query(p):Query<Page>|async move{
            let storage=s.media.clone();
            s.view(k,move|d,t,a|crate::media::list(d,t,a,p,storage.as_deref())).await}))
        .route("/admin/media/{id}",delete(|State(s):App,k:Bearer,Path(id):Path<i64>|async move{
            s.edit(k,move|d,t,a|crate::media::remove(d,t,a,id)).await}))
        .route("/members/cards",post(|State(s):App,k:Bearer,Input(i):Input<crate::geo::Members>|async move{
            s.view(k,move|d,t,_|crate::geo::member_cards(d,t,i)).await}))
        .route("/me/connections",get(|State(s):App,k:Bearer,Query(p):Query<Page>|async move{
            s.view(k,move|d,t,a|crate::geo::history(d,t,a,None,&p)).await}))
        .route("/admin/users/{id}/connections",get(|State(s):App,k:Bearer,Path(id):Path<i64>,Query(p):Query<Page>|async move{
            s.edit(k,move|d,t,a|crate::geo::history(d,t,a,Some(id),&p)).await}))
        .route("/login",post(login).layer(Extension(ConsoleOrigin(console))))
        .route("/session/resume",post(|State(s):App,Bearer(hash):Bearer,Peer(ip):Peer,Input(i):Input<auth::Resume>|async move{
            let peer=s.locate(ip,"login");
            s.write(move|d,t|auth::resume(d,t,&hash,i,peer)).await.map(Json)}))
        .route("/logout",post(|State(s):App,k:Bearer|async move{s.edit(k,|d,t,a|auth::revoke(d,t,a,&a.session)).await}))
        .route("/password",post(password))
        .route("/reset",post(reset))
        .route("/me",get(me).patch(|State(s):App,k:Bearer,Input(i):Input<users::ProfileInput>|async move{s.edit(k,move|d,t,a|users::edit_profile(d,t,a,i)).await}))
        .route("/me/sessions",get(|State(s):App,k:Bearer|async move{s.view(k,auth::sessions).await})
            .delete(|State(s):App,k:Bearer|async move{s.edit(k,|d,t,a|{
                auth::invalidate(d,a.id,t)?;
                crate::events::record(d,t,Some(a.id),"session.revoked_all",a.id,Some(a.id),json!({}))?;
                Ok(json!({"ok":true}))}).await}))
        .route("/me/sessions/{id}",delete(|State(s):App,k:Bearer,Path(id):Path<String>|async move{s.edit(k,move|d,t,a|auth::revoke(d,t,a,&id)).await}))
        .route("/me/cosmetics",get(|State(s):App,k:Bearer,Query(p):Query<Page>|async move{s.view(k,move|d,t,a|gear::inventory(d,t,a.id,&p)).await}))
        .route("/me/equipment",put(|State(s):App,k:Bearer,Input(i):Input<gear::Loadout>|async move{s.edit(k,move|d,t,a|gear::equip(d,t,a,i)).await}))
        .route("/me/avatar",put(|State(s):App,k:Bearer,Input(i):Input<crate::media::PersonalImage>|async move{
            s.edit(k,move|d,t,a|crate::media::select_picture(d,t,a,crate::media::Slot::Avatar,Some(i))).await})
            .delete(|State(s):App,k:Bearer|async move{
                s.edit(k,|d,t,a|crate::media::select_picture(d,t,a,crate::media::Slot::Avatar,None)).await}))
        .route("/me/cover",put(|State(s):App,k:Bearer,Input(i):Input<crate::media::PersonalImage>|async move{
            s.edit(k,move|d,t,a|crate::media::select_picture(d,t,a,crate::media::Slot::Cover,Some(i))).await})
            .delete(|State(s):App,k:Bearer|async move{
                s.edit(k,|d,t,a|crate::media::select_picture(d,t,a,crate::media::Slot::Cover,None)).await}))
        .route("/assets/{id}",get(|State(s):App,k:Bearer,Path(id):Path<i64>|async move{
            s.view(k,move|d,_,_|crate::media::asset(d,id)).await}))
        .route("/cosmetics",get(|State(s):App,k:Bearer,Query(p):Query<Page>|async move{s.view(k,move|d,_,a|gear::catalog(d,a,&p,false)).await}))
        .route("/voice/tickets",post(|State(s):App,k:Bearer,Input(i):Input<voice::TicketInput>|async move{s.edit(k,move|d,t,a|voice::ticket(d,t,a,i)).await}))
        .route("/community",get(|State(s):App,k:Bearer, Query(q):Query<directory::Browse>|async move{
            s.view(k,move|d,t,a|directory::community(d,t,a,q)).await}))
        .route("/community/targets",get(|State(s):App,k:Bearer,Query(q):Query<chat::mentions::Search>|async move{
            s.view(k,move|d,t,a|chat::mentions::search(d,t,a,q)).await}))
        .route("/direct/{member}",put(|State(s):App,k:Bearer,Path(id):Path<i64>|async move{
            s.edit(k,move|d,t,a|chat::direct::open(d,t,a,id)).await}))
        .route("/channels",get(|State(s):App,k:Bearer|async move{
            s.view(k,|d,t,a|directory::list(d,t,a,false)).await}))
        .route("/channels/{channel}",get(|State(s):App,k:Bearer,Path(id):Path<u32>,Query(q):Query<chat::Query>|async move{
            s.view(k,move|d,t,a|chat::read(d,t,a,id,q)).await}))
        .route("/channels/{channel}/messages",post(|State(s):App,k:Bearer,Path(id):Path<u32>,Query(q):Query<chat::Target>,Input(i):Input<rble_protocol::chat::Send>|async move{
            s.submit(k,id,q,crate::extensions::Submission::Send(i)).await}))
        .route("/channels/{channel}/messages/{id}",patch(|State(s):App,k:Bearer,Path(path):Path<(u32,i64)>,Query(q):Query<chat::Target>,Input(i):Input<rble_protocol::chat::Draft>|async move{
            s.submit(k,path.0,q,crate::extensions::Submission::Edit(path.1,i)).await})
            .delete(|State(s):App,k:Bearer,Path(path):Path<(u32,i64)>,Query(q):Query<chat::Target>|async move{
            s.edit(k,move|d,t,a|chat::update(d,t,a,path,q,chat::Action::Withdraw)).await}))
        .route("/channels/{channel}/messages/{id}/pin",put(|State(s):App,k:Bearer,Path(path):Path<(u32,i64)>,Query(q):Query<chat::Target>|async move{
            s.edit(k,move|d,t,a|chat::update(d,t,a,path,q,chat::Action::Pin(true))).await})
            .delete(|State(s):App,k:Bearer,Path(path):Path<(u32,i64)>,Query(q):Query<chat::Target>|async move{
            s.edit(k,move|d,t,a|chat::update(d,t,a,path,q,chat::Action::Pin(false))).await}))
        .route("/channels/{channel}/topics",post(|State(s):App,k:Bearer,Path(id):Path<u32>,Query(q):Query<chat::Target>,Input(i):Input<rble_protocol::chat::NewTopic>|async move{
            s.submit(k,id,q,crate::extensions::Submission::Topic(i)).await}))
        .route("/channels/{channel}/topics/{id}",patch(|State(s):App,k:Bearer,Path(path):Path<(u32,i64)>,Query(q):Query<chat::Target>,Input(i):Input<rble_protocol::chat::TopicSettings>|async move{
            s.edit(k,move|d,t,a|chat::topics::configure(d,t,a,path,q,i)).await}))
        .route("/channels/{channel}/read/{id}",put(|State(s):App,k:Bearer,Path(path):Path<(u32,i64)>,Query(q):Query<chat::Target>|async move{
            s.edit(k,move|d,t,a|chat::topics::read_through(d,t,a,path,q)).await}))
        .route("/admin/channels",get(|State(s):App,k:Bearer|async move{
            s.view(k,|d,t,a|directory::list(d,t,a,true)).await})
            .post(|State(s):App,k:Bearer,Input(i):Input<crate::channel_jobs::Create>|async move{
            s.edit(k,move|d,t,a|crate::channel_jobs::create(d,t,a,i)).await.map(|v|(StatusCode::ACCEPTED,v))}))
        .route("/admin/channels/jobs/{id}",get(|State(s):App,k:Bearer,Path(id):Path<i64>|async move{
            s.view(k,move|d,_,a|crate::channel_jobs::status(d,a,id)).await}))
        .route("/admin/channels/{instance}/archive",post(|State(s):App,k:Bearer,Path(key):Path<String>|async move{
            s.edit(k,move|d,t,a|crate::channel_jobs::archive(d,t,a,key)).await.map(|v|(StatusCode::ACCEPTED,v))}))
        .route("/admin/channels/layout",put(|State(s):App,k:Bearer,Input(i):Input<rble_protocol::chat::Layout>|async move{
            s.edit(k,move|d,t,a|directory::layout(d,t,a,i)).await}))
        .route("/admin/channels/{instance}",get(|State(s):App,k:Bearer,Path(key):Path<String>|async move{
            s.view(k,move|d,_,a|{a.require(crate::Permissions::CHANNELS_MANAGE)?;Ok(json!(directory::channel(d,&key)?))}).await})
            .put(|State(s):App,k:Bearer,Path(key):Path<String>,Input(i):Input<rble_protocol::chat::Profile>|async move{
            s.edit(k,move|d,t,a|directory::configure(d,t,a,key,i)).await}))
        .route("/ws",get(ws::upgrade))
        .route("/ws/tickets",post(ws::ticket))
        .route("/admin",get(admin))
        .route("/client-config",get(client_config))
        .route("/admin/config",get(|State(s):App,k:Bearer|async move{
            s.view(k,|d,_,a|config::read(d,a)).await})
            .put(|State(s):App,k:Bearer,Input(i):Input<config::Publish>|async move{
            s.edit(k,move|d,t,a|config::publish(d,t,a,i)).await}))
        .route("/admin/config/preview",post(|State(s):App,k:Bearer,Input(i):Input<config::Preview>|async move{
            s.configured_snapshot(k,Some(i)).await.map(Json)}))
        .route("/admin/config/rollback",post(|State(s):App,k:Bearer,Input(i):Input<config::Rollback>|async move{
            s.edit(k,move|d,t,a|config::rollback(d,t,a,i)).await}))
        .route("/admin/status",get(status))
        .route("/admin/users",get(list_users))
        .route("/admin/users/{id}/voice-move",get(|State(s):App,k:Bearer,Path(id):Path<i64>|async move{
            s.view(k,move|d,t,a|voice::moves::destinations(d,t,a,id)).await})
            .put(|State(s):App,Bearer(hash):Bearer,Path(id):Path<i64>,Input(i):Input<voice::moves::Move>|async move{
            s.move_voice(hash,id,i).await.map(Json)}))
        .route("/admin/users/{id}/voice-mute",put(|State(s):App,k:Bearer,Path(id):Path<i64>,Input(i):Input<users::VoiceMute>|async move{
            s.edit(k,move|d,t,a|users::voice_mute(d,t,a,id,i)).await}))
        .route("/admin/users/{id}",patch(|State(s):App,k:Bearer,Path(id):Path<i64>,Input(i):Input<users::AdminProfile>|async move{
            s.edit(k,move|d,t,a|users::update_account(d,t,a,id,i)).await}))
        .route("/admin/users/{id}/{action}",post(|State(s):App,k:Bearer,Path((id,action)):Path<(i64,String)>|async move{
            s.edit(k,move|d,t,a|users::manage(d,t,a,id,&action)).await}))
        .route("/admin/users/{id}/roles/{role}",put(|State(s):App,k:Bearer,Path((id,r)):Path<(i64,i64)>|async move{
            s.edit(k,move|d,t,a|policy::set_role(d,t,a,id,r,true)).await})
            .delete(|State(s):App,k:Bearer,Path((id,r)):Path<(i64,i64)>|async move{
            s.edit(k,move|d,t,a|policy::set_role(d,t,a,id,r,false)).await}))
        .route("/admin/roles",get(|State(s):App,k:Bearer|async move{s.view(k,|d,_,a|policy::roles(d,a)).await})
            .post(|State(s):App,k:Bearer,Input(i):Input<policy::RoleInput>|async move{s.edit(k,move|d,t,a|policy::save_role(d,t,a,None,i)).await}))
        .route("/admin/roles/{id}",put(|State(s):App,k:Bearer,Path(id):Path<i64>,Input(i):Input<policy::RoleInput>|async move{
            s.edit(k,move|d,t,a|policy::save_role(d,t,a,Some(id),i)).await})
            .delete(|State(s):App,k:Bearer,Path(id):Path<i64>|async move{
            s.edit(k,move|d,t,a|policy::delete_role(d,t,a,id)).await}))
        .route("/admin/roles/batch",post(|State(s):App,k:Bearer,Input(i):Input<policy::Batch>|async move{
            s.edit(k,move|d,t,a|policy::batch(d,t,a,i)).await}))
        .route("/admin/role-grants",get(|State(s):App,k:Bearer|async move{
            s.view(k,gear::groups::list).await})
            .post(|State(s):App,k:Bearer,Input(i):Input<gear::groups::Distribution>|async move{
            s.edit(k,move|d,t,a|gear::groups::distribute(d,t,a,i)).await}))
        .route("/admin/role-grants/{id}",delete(|State(s):App,k:Bearer,Path(id):Path<i64>|async move{
            s.edit(k,move|d,t,a|gear::groups::revoke(d,t,a,id)).await}))
        .route("/admin/overrides",get(|State(s):App,k:Bearer,Query(p):Query<Page>|async move{
            s.view(k,move|d,_,a|policy::overrides(d,a,&p)).await})
            .put(|State(s):App,k:Bearer,Input(i):Input<policy::OverrideInput>|async move{
            s.edit(k,move|d,t,a|policy::set_override(d,t,a,i)).await}))
        .route("/admin/invites",get(|State(s):App,k:Bearer,Query(p):Query<Page>|async move{s.view(k,move|d,_,a|users::list_invites(d,a,&p)).await})
            .post(|State(s):App,k:Bearer,Input(i):Input<users::Invite>|async move{
                s.edit(k,move|d,t,a|users::create_invite(d,t,a,i)).await.map(|j|(StatusCode::CREATED,j))}))
        .route("/admin/invites/{id}/revoke",post(|State(s):App,k:Bearer,Path(id):Path<i64>|async move{
            s.edit(k,move|d,t,a|users::revoke_invite(d,t,a,id)).await}))
        .route("/admin/audit",get(|State(s):App,k:Bearer,Query(p):Query<Page>|async move{s.view(k,move|d,_,a|users::audit(d,a,&p)).await}))
        .route("/admin/cosmetics",get(|State(s):App,k:Bearer,Query(p):Query<Page>|async move{s.view(k,move|d,_,a|gear::catalog(d,a,&p,true)).await})
            .post(|State(s):App,k:Bearer,Input(i):Input<gear::Cosmetic>|async move{s.edit(k,move|d,t,a|gear::save(d,t,a,None,i)).await}))
        .route("/admin/cosmetics/{id}",put(|State(s):App,k:Bearer,Path(id):Path<i64>,Input(i):Input<gear::Cosmetic>|async move{
            s.edit(k,move|d,t,a|gear::save(d,t,a,Some(id),i)).await}))
        .route("/admin/users/{id}/grants",post(|State(s):App,k:Bearer,Path(id):Path<i64>,Input(i):Input<gear::Grant>|async move{
            s.edit(k,move|d,t,a|gear::grant(d,t,a,id,i)).await})
            .get(|State(s):App,k:Bearer,Path(id):Path<i64>,Query(p):Query<Page>|async move{
            s.view(k,move|d,t,a|{a.require(crate::Permissions::COSMETICS_GRANT)?;gear::inventory(d,t,id,&p)}).await}))
        .route("/admin/grants/{id}",delete(|State(s):App,k:Bearer,Path(id):Path<i64>|async move{s.edit(k,move|d,t,a|gear::revoke(d,t,a,id)).await}));
    root.route(
        "/openapi.json",
        get(|| async {
            (
                [(header::CONTENT_TYPE, "application/json")],
                include_str!("../openapi.json"),
            )
        }),
    )
    .route("/healthz", get(|| async { Json(json!({"ok":true})) }))
    .route(
        "/readyz",
        get(|State(s): App| async move {
            s.read(|d, _| {
                crate::events::latest(d)?;
                Ok(Json(json!({"ok":true})))
            })
            .await
        }),
    )
    .nest("/api/v1", routes)
    .fallback(|| async { Error::NOT_FOUND })
    .layer(DefaultBodyLimit::max(32 * 1024))
    .layer(tower_http::timeout::TimeoutLayer::with_status_code(
        StatusCode::REQUEST_TIMEOUT,
        Duration::from_secs(15),
    ))
    .layer(cors)
    .layer(middleware::from_fn_with_state(
        Arc::new(Gate {
            origins,
            limits: Limits::default(),
            private: service.unmetered_members.then(|| service.clone()),
        }),
        protect,
    ))
    .with_state(service)
}
