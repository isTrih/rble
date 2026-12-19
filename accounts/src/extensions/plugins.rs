//! Compile, validate and warm the replacement before a compare-and-swap.
//! SQLite owns the active revision. Cached machine code is replaceable and
//! cannot outlive the persisted authorization of an invocation.
use super::{
    Actor, Capability, P, Scope,
    guest::{self, Program},
};
use crate::{
    Error, Result, Service,
    api::{Bearer, Input},
    auth, config, events,
    security::digest,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, FromRequest, Path, Request, State},
    routing::{get, post, put},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

pub(super) const BREAKER: i64 = 3;
const BAD: Error = Error::bad("invalid_manifest");
pub(super) const CHANGED: Error = Error::conflict("stale_extension");
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Hook {
    BeforeMessageSend,
    CheckCustomPermission,
    ResolveClientConfig,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    abi: u32,
    version: String,
    pub sha256: String,
    pub scope: Scope,
    #[serde(default)]
    pub hooks: Vec<Hook>,
    #[serde(default)]
    pub roles: Vec<i64>,
    #[serde(default)]
    pub cosmetics: Vec<i64>,
    #[serde(default)]
    pub config: Value,
}
impl Manifest {
    fn check(&self, db: &Connection, a: &Actor) -> Result<()> {
        self.scope.validate(db, a, "wasm")?;
        if self.abi != 1
            || self.version.len() > 48
            || semver::Version::parse(&self.version).is_err()
            || self.sha256.len() != 64
            || !self.sha256.bytes().all(|x| x.is_ascii_hexdigit())
            || (!self.config.is_null() && !self.config.is_object())
            || self.config.to_string().len() > 4096
            || !super::unique(&self.hooks, 3)
            || !super::unique(&self.roles, 16)
            || !super::unique(&self.cosmetics, 64)
            || (self.hooks.is_empty() && self.scope.events.is_empty())
            || self.scope.has(Capability::Roles) == self.roles.is_empty()
            || self.scope.has(Capability::Cosmetics) == self.cosmetics.is_empty()
        {
            return Err(BAD);
        }
        for hook in &self.hooks {
            match hook {
                Hook::ResolveClientConfig => a.require(P::CONFIG_PUBLISH)?,
                Hook::BeforeMessageSend | Hook::CheckCustomPermission => {
                    a.require(P::MESSAGES_MODERATE)?;
                    if self.scope.channels.is_empty() {
                        return Err(BAD);
                    }
                    if *hook == Hook::BeforeMessageSend {
                        self.scope.require(Capability::ReadText)?
                    }
                }
            }
        }
        for id in &self.roles {
            check_role(db, a, *id)?;
        }
        for id in &self.cosmetics {
            if !db
                .prepare_cached("SELECT 1 FROM cosmetics WHERE id=? AND active")?
                .exists([id])?
            {
                return Err(BAD);
            }
        }
        Ok(())
    }
}

// A role edited after installation must not turn a level reward into a
// management capability. Never grant (or remove) either built-in role.
pub(super) fn check_role(db: &Connection, a: &Actor, id: i64) -> Result<()> {
    let allowed = P::VOICE_CONNECT
        | P::CHANNEL_VIEW
        | P::MESSAGES_SEND
        | P::THREADS_CREATE
        | P::MEDIA_UPLOAD
        | P::FILES_UPLOAD;
    if !db.prepare_cached("SELECT 1 FROM roles WHERE id=?1 AND NOT protected AND priority<?2 AND permissions & ~?3=0
        AND NOT EXISTS(SELECT 1 FROM permission_overrides WHERE subject='role' AND subject_id=?1 AND (allow|deny) & ~?3 != 0)")?
        .exists(params![id,a.priority,(allowed & a.permissions).bits()])? {
        return Err(Error::FORBIDDEN)
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Cache {
    slots: guest::Slots,
    upload: tokio::sync::Mutex<()>,
    programs: Mutex<HashMap<i64, (String, Arc<Program>)>>,
    compiler: Arc<tokio::sync::Mutex<()>>,
}
impl Cache {
    fn get(&self, id: i64, hash: &str) -> Option<Arc<Program>> {
        self.programs
            .lock()
            .ok()?
            .get(&id)
            .filter(|(key, _)| key == hash)
            .map(|(_, p)| p.clone())
    }
    fn put(&self, id: i64, hash: String, code: Arc<Program>) -> Result<()> {
        self.programs
            .lock()
            .map_err(|_| Error::INTERNAL)?
            .insert(id, (hash, code));
        Ok(())
    }
    pub(super) async fn program(&self, s: &Service, id: i64, m: &Manifest) -> Result<Arc<Program>> {
        if let Some(program) = self.get(id, &m.sha256) {
            return Ok(program);
        }
        let permit = self.compiler.clone().lock_owned().await;
        if let Some(program) = self.get(id, &m.sha256) {
            return Ok(program);
        }
        let bytes = s
            .read(move |db, _| {
                Ok(db.query_row(
                    "SELECT p.module FROM plugins p JOIN extensions e USING(id)
            WHERE p.id=? AND e.enabled",
                    [id],
                    |r| r.get::<_, Vec<u8>>(0),
                )?)
            })
            .await?;
        let program = compile(permit, self.slots.clone(), bytes, m).await?;
        self.put(id, m.sha256.clone(), program.clone())?;
        Ok(program)
    }
}

async fn compile(
    permit: tokio::sync::OwnedMutexGuard<()>,
    slots: guest::Slots,
    bytes: Vec<u8>,
    m: &Manifest,
) -> Result<Arc<Program>> {
    if digest(&bytes) != m.sha256 {
        return Err(Error::bad("plugin_digest"));
    }
    let program = tokio::task::spawn_blocking(move || {
        let _guard = permit;
        Program::compile(&bytes, slots)
    })
    .await
    .map_err(|_| Error::INTERNAL)??;
    let ready = program
        .call(
            json!({"abi":1,"hook":"init","config":m.config}),
            Duration::from_millis(75),
        )
        .await?;
    if !ready.output.commands.is_empty()
        || ready.output.settings.is_some()
        || ready.output.allow == Some(false)
    {
        return Err(Error::bad("plugin_initialization"));
    }
    Ok(program)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Upload {
    name: String,
    revision: i64,
    manifest: Manifest,
    module: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    revision: i64,
}

fn changed(db: &Connection, t: i64, actor: i64, id: i64, action: &str) -> Result<()> {
    super::audit(db, t, actor, action, id)?;
    config::invalidate(db, t, config::current(db)?)
}
pub(super) fn cursor(id: i64) -> String {
    format!("wasm:{id}")
}

fn reset(db: &Connection, id: i64, preserve: bool) -> Result<()> {
    if !preserve {
        db.execute(
            "INSERT INTO consumer_offsets(consumer,cursor) VALUES(?,?)
        ON CONFLICT(consumer) DO UPDATE SET cursor=excluded.cursor",
            params![cursor(id), events::latest(db)?],
        )?;
    }
    db.execute(
        "UPDATE plugins SET failures=0,error_code=NULL,error_at=NULL WHERE id=?",
        [id],
    )?;
    Ok(())
}

async fn install(s: Service, key: Bearer, id: Option<i64>, req: Request) -> Result<Json<Value>> {
    // Verify the principal before accepting a larger-than-normal JSON body.
    let auth = key.0.clone();
    s.read(move |db, t| {
        let a = auth::authenticate(db, t, &auth)?;
        a.require(P::PLUGINS_MANAGE)?;
        if let Some(id) = id {
            super::owned(db, &a, id, "wasm")?;
        }
        Ok(())
    })
    .await?;
    // Only one large request body can be held in memory. A slow uploader
    // cannot occupy the compiler or block an already active module.
    let _receiving = s
        .extensions
        .plugins
        .upload
        .try_lock()
        .map_err(|_| Error::BUSY)?;
    let Input(data) = Input::<Upload>::from_request(req, &s).await?;
    let Upload {
        name,
        revision,
        manifest,
        module,
    } = data;
    let preview = manifest.clone();
    let auth = key.0.clone();
    s.read(move |db, t| preview.check(db, &auth::authenticate(db, t, &auth)?))
        .await?;
    let permit = s
        .extensions
        .plugins
        .compiler
        .clone()
        .try_lock_owned()
        .map_err(|_| Error::BUSY)?;
    let bytes = match (module,id) {
        (Some(module),_)=>STANDARD.decode(module).map_err(|_| BAD)?,
        (None,Some(id))=>s.read(move |db,_|Ok(db.query_row("SELECT module FROM plugins JOIN extensions USING(id) WHERE id=? AND revision=?",
            params![id,revision],|r|r.get::<_,Vec<u8>>(0))?)).await?,
        _=>return Err(BAD),
    };
    if bytes.len() > guest::MAX_MODULE {
        return Err(BAD);
    }
    let candidate = compile(
        permit,
        s.extensions.plugins.slots.clone(),
        bytes.clone(),
        &manifest,
    )
    .await?;
    let hash = manifest.sha256.clone();
    let runtime = s.extensions.clone();
    let result = s
        .edit(key, move |db, t, a| {
            manifest.check(db, a)?;
            let (id, action, preserve) = if let Some(id) = id {
                super::owned(db, a, id, "wasm")?;
                // Replay only when the active grant is unchanged. New privileges
                // must not give access to the backlog of a different grant.
                let old: String =
                    db.query_row("SELECT manifest FROM plugins WHERE id=?", [id], |r| {
                        r.get(0)
                    })?;
                let prior = serde_json::from_str::<Manifest>(&old)?;
                let preserve =
                    db.query_row("SELECT enabled FROM extensions WHERE id=?", [id], |r| {
                        r.get::<_, bool>(0)
                    })? && prior.scope == manifest.scope
                        && prior.roles == manifest.roles
                        && prior.cosmetics == manifest.cosmetics;
                // A sponsor cannot be silently changed to another administrator.
                if db.execute(
                    "UPDATE extensions SET scope=?,revision=revision+1,enabled=1
                WHERE id=? AND sponsor=? AND name=? AND revision=?",
                    params![
                        serde_json::to_string(&manifest.scope)?,
                        id,
                        a.id,
                        name,
                        revision
                    ],
                )? != 1
                {
                    return Err(CHANGED);
                }
                (id, "plugin.replaced", preserve)
            } else {
                if revision != 0 {
                    return Err(CHANGED);
                }
                (
                    super::create(db, t, a, &name, &manifest.scope, None)?,
                    "plugin.installed",
                    false,
                )
            };
            db.execute(
                "INSERT INTO plugins(id,manifest,module) VALUES(?,?,?) ON CONFLICT(id)
            DO UPDATE SET manifest=excluded.manifest,module=excluded.module",
                params![id, serde_json::to_string(&manifest)?, bytes],
            )?;
            reset(db, id, preserve)?;
            changed(db, t, a.id, id, action)?;
            runtime.activated.notify_one();
            Ok(json!({"id":id,"revision":revision+1,"enabled":true}))
        })
        .await?;
    s.extensions.plugins.put(
        result.0["id"].as_i64().ok_or(Error::INTERNAL)?,
        hash,
        candidate,
    )?;
    Ok(result)
}

async fn lifecycle(
    State(s): State<Service>,
    key: Bearer,
    Path((id, action)): Path<(i64, String)>,
    Input(expected): Input<Revision>,
) -> Result<Json<Value>> {
    let enable = matches!(action.as_str(), "enable" | "reload");
    let remove = action == "uninstall";
    if !(enable || remove || action == "disable") {
        return Err(Error::NOT_FOUND);
    }
    let runtime = s.extensions.clone();
    let cache = &s.extensions.plugins;
    let candidate = if enable {
        let auth = key.0.clone();
        let (m, bytes) = s
            .read(move |db, t| {
                let a = auth::authenticate(db, t, &auth)?;
                super::owned(db, &a, id, "wasm")?;
                let (raw, bytes): (String, Vec<u8>) = db.query_row(
                    "SELECT p.manifest,p.module FROM plugins p JOIN
                extensions e USING(id) WHERE id=? AND e.revision=?",
                    params![id, expected.revision],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                let m: Manifest = serde_json::from_str(&raw)?;
                m.check(db, &a)?;
                Ok((m, bytes))
            })
            .await?;
        let permit = cache
            .compiler
            .clone()
            .try_lock_owned()
            .map_err(|_| Error::BUSY)?;
        let module = compile(permit, cache.slots.clone(), bytes, &m).await?;
        Some((m.sha256, module))
    } else {
        None
    };
    let result = s
        .edit(key, move |db, t, a| {
            super::owned(db, a, id, "wasm")?;
            let active = db.query_row("SELECT enabled FROM extensions WHERE id=?", [id], |r| {
                r.get::<_, bool>(0)
            })?;
            if enable {
                let raw: String =
                    db.query_row("SELECT manifest FROM plugins WHERE id=?", [id], |r| {
                        r.get(0)
                    })?;
                serde_json::from_str::<Manifest>(&raw)?.check(db, a)?;
            }
            if db.execute(
                "UPDATE extensions SET enabled=?,revision=revision+1,removed_at=?
            WHERE id=? AND revision=?",
                params![enable, remove.then_some(t), id, expected.revision],
            )? != 1
            {
                return Err(CHANGED);
            }
            if remove {
                db.execute("DELETE FROM plugins WHERE id=?", [id])?;
                db.execute(
                    "DELETE FROM consumer_offsets WHERE consumer=?",
                    [cursor(id)],
                )?;
            } else if enable {
                reset(db, id, active)?;
                runtime.activated.notify_one();
            }
            let audit = match action.as_str() {
                "reload" => "plugin.reloaded",
                "enable" => "plugin.enabled",
                "uninstall" => "plugin.uninstalled",
                _ => "plugin.disabled",
            };
            changed(db, t, a.id, id, audit)?;
            Ok(json!({"id":id,"enabled":enable,"revision":expected.revision+1}))
        })
        .await?;
    if let Some((hash, module)) = candidate {
        cache.put(id, hash, module)?;
    } else {
        cache
            .programs
            .lock()
            .map_err(|_| Error::INTERNAL)?
            .remove(&id);
    }
    Ok(result)
}

fn inventory(db: &Connection, a: &Actor) -> Result<Value> {
    let mut list = super::list(db, a, "wasm")?;
    let mut status = db.prepare_cached(
        "SELECT manifest,failures,error_code,error_at,calls,last_us,last_fuel,length(module)
        FROM plugins WHERE id=?",
    )?;
    let mut errors = db.prepare_cached(
        "SELECT at,revision,code FROM plugin_errors WHERE plugin=? ORDER BY id DESC LIMIT 16",
    )?;
    for entry in &mut list {
        let id = entry["id"].as_i64().ok_or(Error::STORAGE)?;
        let mut rows = status.query([id])?;
        let row = rows.next()?.ok_or(Error::STORAGE)?;
        let manifest: Manifest = serde_json::from_str(&row.get::<_, String>(0)?)?;
        entry["manifest"] = json!(manifest);
        let failures: i64 = row.get(1)?;
        entry["status"] = json!({"failures":failures,"tripped":failures>=BREAKER,
            "last_error":row.get::<_,Option<String>>(2)?,"error_at":row.get::<_,Option<i64>>(3)?,
            "calls":row.get::<_,i64>(4)?,"last_us":row.get::<_,Option<i64>>(5)?,
            "last_fuel":row.get::<_,Option<i64>>(6)?,"bytes":row.get::<_,i64>(7)?});
        let recent = errors
            .query_map([id], |r| {
                Ok(json!({"at":r.get::<_,i64>(0)?,
            "revision":r.get::<_,i64>(1)?,"code":r.get::<_,String>(2)?}))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        entry["errors"] = json!(recent);
    }
    Ok(json!({"items":list}))
}

pub(super) fn routes() -> Router<Service> {
    let upload = Router::new()
        .route(
            "/admin/plugins",
            post(|State(s): State<Service>, k: Bearer, r: Request| install(s, k, None, r)),
        )
        .route(
            "/admin/plugins/{id}",
            put(
                |State(s): State<Service>, k: Bearer, Path(id): Path<i64>, r: Request| {
                    install(s, k, Some(id), r)
                },
            ),
        )
        .layer(DefaultBodyLimit::max(1440 * 1024));
    Router::new()
        .route(
            "/admin/plugins",
            get(|State(s): State<Service>, k: Bearer| async move {
                s.view(k, |d, _, a| inventory(d, a)).await
            }),
        )
        .route("/admin/plugins/{id}/{action}", post(lifecycle))
        .merge(upload)
}
