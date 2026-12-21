//! Native administration. An explicit operation allowlist keeps paths, HTTP
//! verbs and credentials inside Rust. Authorization is rechecked by the server.
use crate::{Error, Result, Session};
pub use rble_protocol::release::Channel as ReleaseChannel;
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};
mod extensions;
pub use extensions::{PluginAction, plugin_file};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum List {
    Users,
    Invites,
    Audit,
    Roles,
    Overrides,
    Cosmetics,
    Catalog,
    Grants,
    Media,
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountAction {
    Disable,
    Enable,
    Signout,
    Reset,
}
#[derive(Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Distribution {
    Bind,
    Individual,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    Status,
    Extensions {
        plugins: bool,
    },
    CreateBot {
        body: Value,
    },
    RotateBot {
        id: u64,
        revision: u64,
        valid_days: u16,
    },
    RevokeBot {
        id: u64,
    },
    SavePlugin {
        id: Option<u64>,
        body: Value,
    },
    Plugin {
        id: u64,
        revision: u64,
        action: PluginAction,
    },
    Releases,
    PreviewRelease {
        channel: ReleaseChannel,
    },
    AnnounceRelease {
        channel: ReleaseChannel,
        expected_revision: u64,
        digest: String,
    },
    ClientConfig,
    PreviewConfig {
        body: Value,
    },
    PublishConfig {
        body: Value,
    },
    RestoreConfig {
        expected_revision: u64,
        revision: u64,
    },
    List {
        resource: List,
        #[serde(default)]
        cursor: u64,
        #[serde(default)]
        q: String,
        user: Option<u64>,
    },
    Account {
        id: u64,
        action: AccountAction,
    },
    VoiceMute {
        id: u64,
        muted: bool,
    },
    VoiceDestinations {
        id: u64,
    },
    VoiceMove {
        id: u64,
        visit: String,
        instance: String,
    },
    DeleteRole {
        id: u64,
    },
    BatchRoles {
        users: Vec<u64>,
        #[serde(default)]
        add: Vec<u64>,
        #[serde(default)]
        remove: Vec<u64>,
    },
    RoleGrants,
    Distribute {
        role_id: u64,
        cosmetic_id: u64,
        mode: Distribution,
        expires_at: Option<i64>,
    },
    Unbind {
        id: u64,
    },
    Level {
        id: u64,
        body: Value,
    },
    Invite {
        label: String,
        max_uses: u32,
        hours: u32,
    },
    RevokeInvite {
        id: u64,
    },
    Role {
        id: Option<u64>,
        body: Value,
    },
    Assign {
        user: u64,
        role: u64,
        grant: bool,
    },
    Override {
        body: Value,
    },
    Cosmetic {
        id: Option<u64>,
        body: Value,
    },
    Grant {
        user: u64,
        cosmetic_id: u64,
        expires_at: Option<i64>,
    },
    RevokeGrant {
        id: u64,
    },
    RemoveMedia {
        id: u64,
    },
}

impl Session {
    pub async fn administer(&self, operation: Operation) -> Result<Value> {
        use Operation::*;
        let (method, path, body) = match operation {
            Status => (Method::GET, "admin/status".into(), None),
            Extensions { plugins } => return self.extension_inventory(plugins).await,
            CreateBot { body } => (Method::POST, "admin/bots".into(), Some(body)),
            RotateBot {
                id,
                revision,
                valid_days,
            } => (
                Method::POST,
                format!("admin/bots/{id}/rotate"),
                Some(json!({"revision":revision,"valid_days":valid_days})),
            ),
            RevokeBot { id } => (Method::DELETE, format!("admin/bots/{id}"), None),
            SavePlugin { id, body } => save("plugins", id, body),
            Plugin {
                id,
                revision,
                action,
            } => (
                Method::POST,
                format!("admin/plugins/{id}/{}", action.path()),
                Some(json!({"revision":revision})),
            ),
            Releases => (Method::GET, "admin/releases".into(), None),
            PreviewRelease { channel } => (
                Method::POST,
                "admin/releases/preview".into(),
                Some(json!({"channel":channel})),
            ),
            AnnounceRelease {
                channel,
                expected_revision,
                digest,
            } => (
                Method::PUT,
                "admin/releases".into(),
                Some(
                    json!({"channel":channel,"expected_revision":expected_revision,"digest":digest}),
                ),
            ),
            ClientConfig => (Method::GET, "admin/config".into(), None),
            PreviewConfig { mut body } => {
                // Native editors can preview a draft on this device without
                // forwarding a session identity through the UI.
                if body.is_object()
                    && body.get("account").is_none()
                    && body.get("device_id").is_none()
                {
                    let device = self
                        .devices()
                        .await?
                        .into_iter()
                        .find(|d| d.current)
                        .ok_or(Error::Protocol)?;
                    body["account"] = json!(self.user.id);
                    body["device_id"] = json!(device.device_id);
                }
                (Method::POST, "admin/config/preview".into(), Some(body))
            }
            PublishConfig { body } => (Method::PUT, "admin/config".into(), Some(body)),
            RestoreConfig {
                expected_revision,
                revision,
            } => (
                Method::POST,
                "admin/config/rollback".into(),
                Some(json!({"expected_revision":expected_revision,"revision":revision})),
            ),
            List {
                resource,
                cursor,
                q,
                user,
            } => {
                let mut path = match resource {
                    self::List::Users => "admin/users".into(),
                    self::List::Invites => "admin/invites".into(),
                    self::List::Audit => "admin/audit".into(),
                    self::List::Roles => "admin/roles".into(),
                    self::List::Overrides => "admin/overrides".into(),
                    self::List::Cosmetics => "admin/cosmetics".into(),
                    self::List::Catalog => "cosmetics".into(),
                    self::List::Grants => {
                        format!("admin/users/{}/grants", user.ok_or(Error::Protocol)?)
                    }
                    self::List::Media => "admin/media".into(),
                };
                if !matches!(resource, self::List::Roles) {
                    let mut url = reqwest::Url::parse(&self.server().api_root())
                        .map_err(|_| Error::Protocol)?;
                    url.query_pairs_mut()
                        .append_pair("limit", "50")
                        .append_pair("cursor", &cursor.to_string());
                    if !q.is_empty() {
                        url.query_pairs_mut().append_pair("q", &q);
                    }
                    path.push('?');
                    path.push_str(url.query().ok_or(Error::Protocol)?);
                }
                (Method::GET, path, None)
            }
            Account { id, action } => {
                let op = match action {
                    AccountAction::Disable => "disable",
                    AccountAction::Enable => "enable",
                    AccountAction::Signout => "signout",
                    AccountAction::Reset => "reset",
                };
                (Method::POST, format!("admin/users/{id}/{op}"), None)
            }
            VoiceDestinations { id } => (Method::GET, format!("admin/users/{id}/voice-move"), None),
            VoiceMove {
                id,
                visit,
                instance,
            } => (
                Method::PUT,
                format!("admin/users/{id}/voice-move"),
                Some(json!({"visit":visit,"instance":instance})),
            ),
            DeleteRole { id } => (Method::DELETE, format!("admin/roles/{id}"), None),
            BatchRoles { users, add, remove } => (
                Method::POST,
                "admin/roles/batch".into(),
                Some(json!({"users":users,"add":add,"remove":remove})),
            ),
            RoleGrants => (Method::GET, "admin/role-grants".into(), None),
            Distribute {
                role_id,
                cosmetic_id,
                mode,
                expires_at,
            } => (
                Method::POST,
                "admin/role-grants".into(),
                Some(
                    json!({"role_id":role_id,"cosmetic_id":cosmetic_id,"mode":mode,"expires_at":expires_at}),
                ),
            ),
            Unbind { id } => (Method::DELETE, format!("admin/role-grants/{id}"), None),
            Level { id, body } => (Method::PATCH, format!("admin/users/{id}"), Some(body)),
            VoiceMute { id, muted } => (
                Method::PUT,
                format!("admin/users/{id}/voice-mute"),
                Some(json!({"muted":muted})),
            ),
            Invite {
                label,
                max_uses,
                hours,
            } => (
                Method::POST,
                "admin/invites".into(),
                Some(json!({"label":label,"max_uses":max_uses,"hours":hours})),
            ),
            RevokeInvite { id } => (Method::POST, format!("admin/invites/{id}/revoke"), None),
            Role { id, body } => save("roles", id, body),
            Assign { user, role, grant } => (
                if grant { Method::PUT } else { Method::DELETE },
                format!("admin/users/{user}/roles/{role}"),
                None,
            ),
            Override { body } => (Method::PUT, "admin/overrides".into(), Some(body)),
            Cosmetic { id, body } => save("cosmetics", id, body),
            Grant {
                user,
                cosmetic_id,
                expires_at,
            } => (
                Method::POST,
                format!("admin/users/{user}/grants"),
                Some(json!({"cosmetic_id":cosmetic_id,"expires_at":expires_at})),
            ),
            RevokeGrant { id } => (Method::DELETE, format!("admin/grants/{id}"), None),
            RemoveMedia { id } => (Method::DELETE, format!("admin/media/{id}"), None),
        };
        self.call(method, &path, body).await
    }
}
fn save(resource: &str, id: Option<u64>, body: Value) -> (Method, String, Option<Value>) {
    match id {
        Some(id) => (Method::PUT, format!("admin/{resource}/{id}"), Some(body)),
        None => (Method::POST, format!("admin/{resource}"), Some(body)),
    }
}
