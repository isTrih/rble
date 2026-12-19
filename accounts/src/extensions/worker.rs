//! Durable, bounded post-commit consumers. No guest is executed under the
//! SQLite writer lock, on an HTTP reactor, or on a voice bridge worker.
use super::{
    Principal,
    guest::Invocation,
    host,
    plugins::{self, BREAKER, CHANGED, Manifest},
};
use crate::{Error, Result, Service, events};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::time::Duration;

pub(super) struct Job {
    pub principal: Principal,
    pub manifest: Manifest,
    pub tripped: bool,
}
impl Job {
    pub(super) fn load(db: &Connection, id: i64) -> Result<Self> {
        let principal = super::load(db, id, "wasm")?;
        let (raw, failures): (String, i64) = db
            .prepare_cached("SELECT manifest,failures FROM plugins WHERE id=?")?
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let manifest = serde_json::from_str(&raw)?;
        Ok(Self {
            principal,
            manifest,
            tripped: failures >= BREAKER,
        })
    }
    pub(super) async fn invoke(
        &self,
        s: &Service,
        hook: &str,
        body: &Value,
        context: Value,
        deadline: Duration,
    ) -> Result<Invocation> {
        if self.tripped {
            return Err(Error::bad("plugin_tripped"));
        }
        let program = s
            .extensions
            .plugins
            .program(s, self.principal.id, &self.manifest)
            .await?;
        program
            .call(
                json!({"abi":1,"hook":hook,"data":body,"context":context,
            "config":self.manifest.config}),
                deadline,
            )
            .await
    }
}

pub(super) fn success(db: &Connection, t: i64, id: i64, call: &Invocation) -> Result<()> {
    db.execute(
        "UPDATE plugins SET calls=calls+1,last_us=?,last_fuel=? WHERE id=?",
        params![call.micros as i64, call.fuel as i64, id],
    )?;
    db.execute(
        "UPDATE extensions SET last_used=? WHERE id=?",
        params![t, id],
    )?;
    Ok(())
}

pub(super) async fn failure(s: &Service, id: i64, rev: i64, why: Error) {
    if matches!(
        why.code,
        "plugin_tripped" | "stale_extension" | "storage_unavailable" | "busy"
    ) {
        return;
    }
    // Only fixed codes enter logs. Private module data, guest strings, request
    // fields, stack traces, and diagnostic byte dumps stay out of the DB.
    let code = if why.code.starts_with("plugin_") {
        why.code
    } else {
        "plugin_rejected"
    };
    let _=s.write(move |db,t|{
        // Count only this revision's last minute. Two widely spaced failures
        // cannot keep extending the window. A tripped plugin stays stopped.
        if db.execute("UPDATE plugins SET failures=1+(SELECT count(*) FROM plugin_errors
                WHERE plugin=?3 AND revision=?5 AND at>?2-60 AND at<=?2),
                calls=calls+1,error_code=?1,error_at=?2
            WHERE id=?3 AND failures<?4 AND EXISTS(SELECT 1 FROM extensions WHERE id=?3 AND revision=?5 AND enabled)",
            params![code,t,id,BREAKER,rev])?==0{return Ok(())}
        db.execute("INSERT INTO plugin_errors(plugin,at,revision,code) VALUES(?,?,?,?)",params![id,t,rev,code])?;
        db.execute("DELETE FROM plugin_errors WHERE plugin=?1 AND id NOT IN
            (SELECT id FROM plugin_errors WHERE plugin=?1 ORDER BY id DESC LIMIT 16)",[id])?;
        if db.prepare("SELECT 1 FROM plugins WHERE id=? AND failures>=?")?.exists(params![id,BREAKER])? {
            super::audit(db,t,id,"plugin.tripped",id)?;
            crate::config::invalidate(db,t,crate::config::current(db)?)?;
        }
        Ok(())
    }).await;
}

fn offset(db: &Connection, id: i64) -> Result<i64> {
    Ok(db
        .prepare_cached("SELECT cursor FROM consumer_offsets WHERE consumer=?")?
        .query_row([plugins::cursor(id)], |r| r.get(0))?)
}

async fn consume(s: &Service, id: i64, revision: i64) -> Result<bool> {
    let pending = s
        .read(move |db, _| {
            let job = Job::load(db, id)?;
            if job.principal.revision != revision || job.tripped {
                return Ok(None);
            }
            let from = offset(db, id)?;
            let (mut items, to) = super::batch(db, &job.principal, from, 1)?;
            if from >= to {
                return Ok(None);
            }
            let event = items.pop();
            let ctx = if let Some(body) = &event {
                host::context(db, &job.principal, body["payload"]["member"].as_i64())?
            } else {
                Value::Null
            };
            Ok(Some((job, from, to, event, ctx)))
        })
        .await?;
    let Some((job, from, to, event, ctx)) = pending else {
        return Ok(false);
    };
    let call = if let Some(body) = &event {
        let mut call = job
            .invoke(s, "event", body, ctx.clone(), Duration::from_millis(50))
            .await?;
        if call.output.settings.is_some() || call.output.allow.is_some() {
            return Err(Error::bad("plugin_output"));
        }
        let actions = std::mem::take(&mut call.output.commands);
        let commands = host::prepare(s, &job.principal, actions).await?;
        Some((call, commands))
    } else {
        None
    };
    s.write(move |db, t| {
        let live = Job::load(db, id)?;
        if live.tripped || live.principal.revision != revision || offset(db, id)? != from {
            return Err(CHANGED);
        }
        if let (Some(event), Some((call, commands))) = (event, call) {
            // A concurrent withdrawal or permission change invalidates the work.
            let (mut current, _) = super::batch(db, &live.principal, from, 1)?;
            if current.pop().as_ref() != Some(&event)
                || host::context(db, &live.principal, event["payload"]["member"].as_i64())? != ctx
            {
                return Err(CHANGED);
            }
            host::apply(db, t, &live.principal, &live.manifest, &event, commands)?;
            success(db, t, id, &call)?;
        }
        db.execute(
            "UPDATE consumer_offsets SET cursor=? WHERE consumer=? AND cursor=?",
            params![to, plugins::cursor(id), from],
        )?;
        Ok(to < events::latest(db)?)
    })
    .await
}

impl Service {
    /// Spawn once in the account process. A crash before commit leaves the
    /// cursor and all domain effects untouched. Every restart scans backlog.
    pub async fn run_extensions(self) {
        let mut changes = self.changes.subscribe();
        // Warm synchronous hooks first. Startup never waits for guest code
        // to start accepting voice tickets or serving the Unix socket.
        let hooks = self
            .read(|db, _| {
                let mut stmt = db.prepare(
                    "SELECT e.id FROM extensions e JOIN plugins p USING(id)
                WHERE e.enabled AND p.failures<? AND json_array_length(p.manifest,'$.hooks')>0
                ORDER BY e.id",
                )?;
                let ids = stmt
                    .query_map([BREAKER], |r| r.get::<_, i64>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(ids)
            })
            .await
            .unwrap_or_default();
        for id in hooks {
            if let Ok(job) = self.read(move |db, _| Job::load(db, id)).await
                && let Err(err) = self
                    .extensions
                    .plugins
                    .program(&self, id, &job.manifest)
                    .await
            {
                failure(&self, id, job.principal.revision, err).await;
            }
        }
        loop {
            let latest = *changes.borrow_and_update();
            let pending=self.read(move|db,_|{
                if !db.prepare_cached("SELECT 1 FROM extensions WHERE kind='wasm' AND enabled
                   AND json_array_length(scope,'$.events')>0 LIMIT 1")?.exists([])? {return Ok(None)}
                let mut stmt=db.prepare_cached("SELECT e.id,e.revision FROM extensions e JOIN plugins p USING(id)
                    JOIN consumer_offsets c ON c.consumer='wasm:'||e.id JOIN accounts a ON a.id=e.sponsor
                    WHERE NOT a.disabled AND e.enabled AND p.failures<? AND c.cursor<?
                    AND json_array_length(e.scope,'$.events')>0 ORDER BY c.cursor,e.id LIMIT 12")?;
                Ok(Some(stmt.query_map(params![BREAKER,latest],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?))
            }).await;
            let mut again = pending.is_err();
            let Some(pending) = pending.unwrap_or_else(|_| Some(vec![])) else {
                // Without consumers ordinary chat and voice traffic never
                // wakes the extension worker. Notify retains a racing install.
                self.extensions.activated.notified().await;
                continue;
            };
            for (id, revision) in pending {
                match consume(&self, id, revision).await {
                    Ok(more) => again |= more,
                    Err(e) if matches!(e.code, "not_found" | "forbidden") => {
                        // Treat a revoked sponsor as a paused grant. Validate
                        // separately so a guest cannot evade its circuit breaker.
                        if self
                            .read(move |db, _| super::load(db, id, "wasm").map(|_| ()))
                            .await
                            .is_ok()
                        {
                            failure(&self, id, revision, e).await;
                            again = true;
                        }
                    }
                    Err(e) => {
                        failure(&self, id, revision, e).await;
                        again = true;
                    }
                }
            }
            if again {
                // Yield the writer between batches even under constant load.
                tokio::time::sleep(Duration::from_millis(25)).await;
            } else if changes.changed().await.is_err() {
                return;
            }
        }
    }
}
