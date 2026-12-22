use crate::{Error, Result, ServerAddress, voice::Voice};
use futures_util::StreamExt;
use reqwest::{Client as Http, Method, header::AUTHORIZATION};
use rustls::{ClientConfig, RootCertStore};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::time::timeout;
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, connect_async_tls_with_config,
    tungstenite::{Message, client::IntoClientRequest, protocol::WebSocketConfig},
};
use zeroize::Zeroizing;

#[derive(Clone, Serialize, Deserialize)]
pub struct Device {
    pub device_id: String,
    pub platform: String,
    pub app_version: String,
    pub icon_pack_version: u32,
}
impl Device {
    pub fn native(device_id: String) -> Self {
        Self {
            device_id,
            platform: if rble_protocol::DEVICE_PLATFORMS.contains(&std::env::consts::OS) {
                std::env::consts::OS
            } else {
                "unknown"
            }
            .into(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            icon_pack_version: crate::config::ICON_PACK_VERSION,
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Identity {
    #[serde(default)]
    pub away: bool,
    pub id: i64,
    pub username: String,
    pub nickname: String,
    pub bio: String,
    pub level: i64,
    pub xp: i64,
    pub permissions: String,
    #[serde(default)]
    pub roles: Vec<i64>,
    pub profile_revision: i64,
    pub equipment: Value,
    pub avatar_asset_id: Option<i64>,
    #[serde(default)]
    pub cover_asset_id: Option<i64>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct ConnectionRecord {
    pub id: i64,
    pub at: i64,
    pub source: String,
    pub device_id: Option<String>,
    pub ip: String,
    pub region: Option<String>,
    pub database_version: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Grant {
    pub grant_id: i64,
    pub cosmetic_id: i64,
    pub kind: String,
    pub name: String,
    pub expires_at: Option<i64>,
    pub asset_id: i64,
    #[serde(default)]
    pub text_only: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub image_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_color: Option<String>,
    #[serde(default)]
    pub revision: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Inventory {
    pub grants: Vec<Grant>,
    pub equipment: Value,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct MemberCard {
    #[serde(default)]
    pub away: bool,
    pub client_version: Option<String>,
    pub id: i64,
    pub nickname: String,
    pub level: i64,
    pub profile_revision: i64,
    pub location: Option<Location>,
    pub equipment: crate::Equipment,
    #[serde(default)]
    pub avatar_asset_id: Option<i64>,
    #[serde(default)]
    pub cover_asset_id: Option<i64>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Location {
    pub country_code: String,
    pub flag: String,
    pub area: String,
    pub label: String,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct LoginDevice {
    pub id: String,
    pub device_id: String,
    pub platform: String,
    pub app_version: String,
    pub icon_pack_version: u32,
    pub created_at: i64,
    pub expires_at: i64,
    pub current: bool,
}

#[derive(Clone)]
pub struct Client {
    pub(crate) server: ServerAddress,
    pub(crate) tls: Arc<ClientConfig>,
    http: Http,
}
#[derive(Clone)]
pub struct Session {
    client: Client,
    token: Arc<Zeroizing<String>>,
    pub(crate) renders: Arc<crate::pictures::Renders>,
    pub(crate) upload_cache: Option<Arc<std::path::PathBuf>>,
    pub user: Identity,
}
#[derive(Deserialize)]
struct Authenticated {
    token: String,
    expires_at: i64,
    resume_token: Option<String>,
    resume_until: Option<i64>,
    user: Identity,
}

/// The only value suitable for storage in the OS credential vault.
/// It is single-use, bound to one installation and never exposed to the UI.
pub struct Renewal {
    token: Zeroizing<String>,
    pub expires_at: i64,
    pub until: i64,
}
impl Renewal {
    pub fn credential(&self) -> &str {
        &self.token
    }
}
impl Authenticated {
    fn into_session(self, client: &Client, remember: bool) -> Result<(Session, Option<Renewal>)> {
        let Self {
            token,
            user,
            expires_at,
            resume_token,
            resume_until,
        } = self;
        let access = Zeroizing::new(token);
        let mut renewal = None;
        match (resume_token.map(Zeroizing::new), resume_until) {
            (Some(token), Some(until))
                if remember && until >= expires_at && !token.is_empty() && *token != *access =>
            {
                renewal = Some(Renewal {
                    token,
                    expires_at,
                    until,
                });
            }
            (None, None) if !remember => {}
            _ => return Err(Error::Protocol),
        }
        if access.is_empty() || expires_at <= 0 {
            return Err(Error::Protocol);
        }
        Ok((
            Session {
                client: client.clone(),
                token: Arc::new(access),
                renders: Default::default(),
                upload_cache: None,
                user,
            },
            renewal,
        ))
    }
}

impl Client {
    /// Optional private CA is scoped to this server instance. TLS verification stays on.
    pub fn new(server: ServerAddress, private_ca: Option<&[u8]>) -> Result<Self> {
        let mut roots = RootCertStore::empty();
        if let Some(ca) = private_ca {
            for cert in rustls_pemfile::certs(&mut &ca[..]) {
                roots
                    .add(cert.map_err(|_| Error::Certificate)?)
                    .map_err(|_| Error::Certificate)?;
            }
            if roots.is_empty() {
                return Err(Error::Certificate);
            }
        } else {
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned())
        }
        // Keep one provider across the CMake-free server build and native GNU,
        // MSVC and Apple clients. rustls deprecated ring for lack of hybrid KEMs.
        #[allow(deprecated)]
        let tls =
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .map_err(|_| Error::Certificate)?
                .with_root_certificates(roots)
                .with_no_client_auth();
        let http = Http::builder()
            .https_only(true)
            .use_preconfigured_tls(tls.clone())
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(Duration::from_secs(15))
            .connect_timeout(Duration::from_secs(5))
            .user_agent(concat!("Rble/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            server,
            tls: Arc::new(tls),
            http,
        })
    }
    pub fn server(&self) -> &ServerAddress {
        &self.server
    }
    pub(crate) async fn readiness(&self) -> Result<()> {
        #[derive(Deserialize)]
        struct Ready {
            ok: bool,
        }
        // Use the login transport (same trust, no proxy and no redirects) but
        // never include a session, device identifier, username or password.
        let url = format!("{}/readyz", self.server.account_origin());
        let mut response = self.http.get(url).send().await?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(Error::Api(response.status().as_u16(), "not_ready".into()));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if bytes.len() + chunk.len() > 256 {
                return Err(Error::Protocol);
            }
            bytes.extend_from_slice(&chunk);
        }
        if serde_json::from_slice::<Ready>(&bytes).is_ok_and(|state| state.ok) {
            Ok(())
        } else {
            Err(Error::Protocol)
        }
    }
    async fn request<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        bearer: Option<&str>,
        body: Option<Value>,
    ) -> Result<T> {
        let mut req = self
            .http
            .request(method, format!("{}/{}", self.server.api_root(), path));
        if let Some(token) = bearer {
            req = req.bearer_auth(token)
        }
        if let Some(data) = body {
            req = req.json(&data)
        }
        let mut response = req.send().await?;
        let status = response.status();
        let mut bytes = Zeroizing::new(Vec::new());
        while let Some(chunk) = response.chunk().await? {
            if bytes.len() + chunk.len() > 2 * 1024 * 1024 {
                return Err(Error::Protocol);
            }
            bytes.extend_from_slice(&chunk);
        }
        if !status.is_success() {
            if status.as_u16() == 401 && bearer.is_some() {
                return Err(Error::Revoked);
            }
            let data: Value = serde_json::from_slice(&bytes).unwrap_or_default();
            let code = data["error"]
                .as_str()
                .filter(|s| s.len() <= 64 && s.bytes().all(|c| c.is_ascii_lowercase() || c == b'_'))
                .unwrap_or("unknown");
            return Err(Error::Api(status.as_u16(), code.to_owned()));
        }
        serde_json::from_slice(&bytes).map_err(|_| Error::Protocol)
    }
    pub async fn sign_in(
        &self,
        name: &str,
        password: &str,
        invite: Option<&str>,
        device: &Device,
        remember: bool,
    ) -> Result<(Session, Option<Renewal>)> {
        let mut body =
            json!({"username":name,"password":password,"device":device,"remember":remember});
        let path = if let Some(invite) = invite {
            body["invite_code"] = json!(invite);
            "register"
        } else {
            "login"
        };
        let auth: Authenticated = self.request(Method::POST, path, None, Some(body)).await?;
        auth.into_session(self, remember)
    }
    pub async fn register(
        &self,
        name: &str,
        password: &str,
        invite: &str,
        device: &Device,
    ) -> Result<Session> {
        Ok(self
            .sign_in(name, password, Some(invite), device, false)
            .await?
            .0)
    }
    pub async fn login(&self, name: &str, password: &str, device: &Device) -> Result<Session> {
        Ok(self.sign_in(name, password, None, device, false).await?.0)
    }
    pub async fn resume(&self, token: String, device: &Device) -> Result<(Session, Renewal)> {
        let token = Zeroizing::new(token);
        self.rotate(&token, device, None).await
    }
    async fn rotate(
        &self,
        credential: &str,
        device: &Device,
        active: Option<&str>,
    ) -> Result<(Session, Renewal)> {
        let auth: Authenticated = self
            .request(
                Method::POST,
                "session/resume",
                Some(credential),
                Some(json!({"device":device,"active_token":active})),
            )
            .await?;
        let (session, proof) = auth.into_session(self, true)?;
        let proof = proof.ok_or(Error::Protocol)?;
        if proof.credential() == credential {
            return Err(Error::Protocol);
        }
        Ok((session, proof))
    }
    pub async fn reset(&self, code: &str, new_password: &str) -> Result<()> {
        self.request::<Value>(
            Method::POST,
            "reset",
            None,
            Some(json!({"reset_code":code,"new_password":new_password})),
        )
        .await?;
        Ok(())
    }
}

pub struct EventSocket(WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>);
impl EventSocket {
    pub async fn next_event(&mut self) -> Result<Value> {
        loop {
            match timeout(Duration::from_secs(80), self.0.next()).await? {
                Some(Ok(Message::Text(data))) => {
                    return serde_json::from_str(&data).map_err(|_| Error::Protocol);
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                Some(Ok(Message::Close(Some(frame)))) if u16::from(frame.code) == 4001 => {
                    return Err(Error::Revoked);
                }
                _ => return Err(Error::Disconnected),
            }
        }
    }
}
impl Session {
    /// Short-lived bearer for authenticated requests. Never persist it.
    pub fn credential(&self) -> &str {
        &self.token
    }
    pub fn server(&self) -> &ServerAddress {
        self.client.server()
    }
    pub(crate) async fn call<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        data: Option<Value>,
    ) -> Result<T> {
        self.client
            .request(method, path, Some(self.credential()), data)
            .await
    }
    /// The caller supplies only a previously validated snapshot for this
    /// device. All targeting data is selected by the authenticated server.
    pub async fn client_config(
        &self,
        previous: Option<&crate::config::Snapshot>,
    ) -> Result<Option<crate::config::Snapshot>> {
        use reqwest::{StatusCode, header};
        let mut request = self
            .client
            .http
            .get(format!("{}/client-config", self.server().api_root()))
            .bearer_auth(self.credential());
        let etag = previous
            .filter(|v| v.valid())
            .map(|v| format!("\"{}\"", v.checksum));
        if let Some(tag) = &etag {
            request = request.header(header::IF_NONE_MATCH, tag);
        }
        let mut response = request.send().await?;
        let tag = response
            .headers()
            .get(header::ETAG)
            .and_then(|h| h.to_str().ok())
            .map(str::to_owned);
        match response.status() {
            StatusCode::UNAUTHORIZED => return Err(Error::Revoked),
            StatusCode::NOT_MODIFIED if etag.is_some() && tag == etag => return Ok(None),
            StatusCode::OK => {}
            _ => return Err(Error::Protocol),
        }
        let mut raw = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if raw.len() + chunk.len() > 16 * 1024 {
                return Err(Error::Protocol);
            }
            raw.extend_from_slice(&chunk);
        }
        let value: crate::config::Snapshot =
            serde_json::from_slice(&raw).map_err(|_| Error::Protocol)?;
        if !value.valid()
            || tag != Some(format!("\"{}\"", value.checksum))
            || previous.is_some_and(|last| value.revision < last.revision)
        {
            return Err(Error::Protocol);
        }
        Ok(Some(value))
    }
    /// Extend a live connection without invalidating voice leases or event streams.
    pub async fn renew(&self, proof: &Renewal, device: &Device) -> Result<Renewal> {
        let (active, rotated) = self
            .client
            .rotate(proof.credential(), device, Some(self.credential()))
            .await?;
        if active.user.id != self.user.id
            || active.credential() != self.credential()
            || rotated.until > proof.until
        {
            return Err(Error::Protocol);
        }
        Ok(rotated)
    }
    pub async fn logout(&self) -> Result<()> {
        self.call::<Value>(Method::POST, "logout", None).await?;
        Ok(())
    }
    pub async fn profile(&self) -> Result<Identity> {
        #[derive(Deserialize)]
        struct Profile {
            user: Identity,
        }
        Ok(self.call::<Profile>(Method::GET, "me", None).await?.user)
    }
    pub async fn edit_profile(&self, nickname: &str, bio: &str) -> Result<Identity> {
        self.patch_profile(json!({"nickname":nickname,"bio":bio}))
            .await
    }
    pub async fn set_away(&self, away: bool) -> Result<Identity> {
        self.patch_profile(json!({"away":away})).await
    }
    async fn patch_profile(&self, patch: Value) -> Result<Identity> {
        #[derive(Deserialize)]
        struct Profile {
            user: Identity,
        }
        Ok(self
            .call::<Profile>(Method::PATCH, "me", Some(patch))
            .await?
            .user)
    }
    pub async fn connections(&self) -> Result<Vec<ConnectionRecord>> {
        self.connection_history(self.user.id).await
    }
    pub async fn connection_history(&self, id: i64) -> Result<Vec<ConnectionRecord>> {
        Ok(self.connection_page(id, 0).await?.0)
    }
    pub async fn connection_page(
        &self,
        id: i64,
        cursor: i64,
    ) -> Result<(Vec<ConnectionRecord>, bool)> {
        if cursor < 0 || id <= 0 {
            return Err(Error::Protocol);
        }
        #[derive(Deserialize)]
        struct History {
            connections: Vec<ConnectionRecord>,
        }
        let path = if id == self.user.id {
            format!("me/connections?limit=21&cursor={cursor}")
        } else {
            format!("admin/users/{id}/connections?limit=21&cursor={cursor}")
        };
        let mut items = self
            .call::<History>(Method::GET, &path, None)
            .await?
            .connections;
        let more = items.len() > 20;
        items.truncate(20);
        Ok((items, more))
    }
    pub async fn inventory(&self) -> Result<Inventory> {
        let mut inventory: Inventory = self
            .call(Method::GET, "me/cosmetics?limit=100", None)
            .await?;
        while inventory.grants.len().is_multiple_of(100) && !inventory.grants.is_empty() {
            let cursor = inventory.grants.last().ok_or(Error::Protocol)?.grant_id;
            let more: Inventory = self
                .call(
                    Method::GET,
                    &format!("me/cosmetics?limit=100&cursor={cursor}"),
                    None,
                )
                .await?;
            if more.grants.is_empty() {
                break;
            }
            if inventory.grants.len() >= 5000 || more.grants.iter().any(|g| g.grant_id <= cursor) {
                return Err(Error::Protocol);
            }
            inventory.grants.extend(more.grants);
        }
        Ok(inventory)
    }
    /// The original inventory endpoint gives grants their catalog name.
    /// A title can have different display text. Fetch only pages containing
    /// missing titles, on wardrobe open, never during chat or a voice event.
    pub async fn wardrobe(&self) -> Result<Inventory> {
        let mut inventory = self.inventory().await?;
        let mut after = 0;
        for _ in 0..50 {
            let Some(first) = inventory
                .grants
                .iter()
                .filter(|g| g.kind == "title" && g.label.is_none() && g.cosmetic_id > after)
                .map(|g| g.cosmetic_id)
                .min()
            else {
                break;
            };
            let route = format!("cosmetics?limit=100&cursor={}", first - 1);
            let page = match self.call::<Value>(Method::GET, &route, None).await {
                Ok(v) => v,
                Err(Error::Revoked) => return Err(Error::Revoked),
                Err(_) => break, // Older servers can still show the grant name.
            };
            let Some(items) = page["items"].as_array() else {
                break;
            };
            for item in items {
                let Some(id) = item["id"].as_i64() else {
                    continue;
                };
                if id < first {
                    continue;
                }
                after = after.max(id);
                if item["kind"] != "title" {
                    continue;
                }
                let style = &item["style"];
                for grant in &mut inventory.grants {
                    if grant.cosmetic_id == id
                        && grant.kind == "title"
                        && grant.revision == item["revision"].as_i64().unwrap_or_default()
                    {
                        grant.image_only = !grant.text_only && !style["text"].is_string();
                        grant.label = style["text"].as_str().map(str::to_owned);
                        grant.background_color =
                            style["background_color"].as_str().map(str::to_owned);
                        grant.color = style["text_color"]
                            .as_str()
                            .or(style["color"].as_str())
                            .map(str::to_owned);
                    }
                }
            }
            if items.len() < 100 || after < first {
                break;
            }
        }
        Ok(inventory)
    }
    pub async fn members(&self, ids: &[i64]) -> Result<Vec<MemberCard>> {
        #[derive(Deserialize)]
        struct Cards {
            members: Vec<MemberCard>,
        }
        let mut all = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(100) {
            let result: Cards = self
                .call(Method::POST, "members/cards", Some(json!({"ids":chunk})))
                .await?;
            if result.members.len() > chunk.len()
                || result.members.iter().any(|m| !chunk.contains(&m.id))
            {
                return Err(Error::Protocol);
            }
            all.extend(result.members);
        }
        Ok(all)
    }
    pub async fn wear(&self, grants: &[i64]) -> Result<Value> {
        self.call(
            Method::PUT,
            "me/equipment",
            Some(json!({"grant_ids":grants})),
        )
        .await
    }
    pub async fn devices(&self) -> Result<Vec<LoginDevice>> {
        #[derive(Deserialize)]
        struct List {
            sessions: Vec<LoginDevice>,
        }
        Ok(self
            .call::<List>(Method::GET, "me/sessions", None)
            .await?
            .sessions)
    }
    pub async fn revoke(&self, session: &str) -> Result<()> {
        if !session
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            return Err(Error::Protocol);
        }
        self.call::<Value>(Method::DELETE, &format!("me/sessions/{session}"), None)
            .await?;
        Ok(())
    }
    pub async fn events(&self, cursor: Option<u64>) -> Result<EventSocket> {
        let mut url = self.server().api_root().replacen("https://", "wss://", 1) + "/ws";
        if let Some(after) = cursor {
            url.push_str(&format!("?cursor={after}"))
        }
        let mut req = url.into_client_request().map_err(|_| Error::Protocol)?;
        let mut header =
            reqwest::header::HeaderValue::from_str(&format!("Bearer {}", self.credential()))
                .map_err(|_| Error::Protocol)?;
        header.set_sensitive(true);
        req.headers_mut().insert(AUTHORIZATION, header);
        let config = WebSocketConfig::default()
            .max_message_size(Some(64 * 1024))
            .max_frame_size(Some(64 * 1024));
        let (socket, _) = timeout(
            Duration::from_secs(10),
            connect_async_tls_with_config(
                req,
                Some(config),
                true,
                Some(Connector::Rustls(self.client.tls.clone())),
            ),
        )
        .await?
        .map_err(|e| match e {
            tokio_tungstenite::tungstenite::Error::Http(r) if r.status() == 401 => Error::Revoked,
            _ => Error::Transport,
        })?;
        Ok(EventSocket(socket))
    }
    pub async fn voice(&self) -> Result<Voice> {
        #[derive(Deserialize)]
        struct Ticket {
            ticket: String,
        }
        let reply: Ticket = self
            .call(Method::POST, "voice/tickets", Some(json!({"server":1})))
            .await?;
        Voice::connect(&self.client, &self.user.username, &reply.ticket).await
    }
}
