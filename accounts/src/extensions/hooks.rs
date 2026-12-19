//! A synchronous policy can only veto an operation that would otherwise pass.
//! The guest never runs in a write transaction. At commit we recover the member
//! from the original bearer and compare the complete, live policy selection.
use super::{
    Actor, P,
    guest::Invocation,
    host,
    plugins::{CHANGED, Hook},
    worker::{self, Job},
};
use crate::{Error, Result, Service, api::Bearer, auth, chat, config};
use axum::Json;
use rble_protocol::chat::{Draft, NewTopic, Send};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::time::Duration;

pub(crate) enum Submission {
    Send(Send),
    Edit(i64, Draft),
    Topic(NewTopic),
}
impl Submission {
    fn apply(
        self,
        db: &Connection,
        t: i64,
        a: &Actor,
        id: u32,
        target: chat::Target,
    ) -> Result<Value> {
        match self {
            Self::Send(input) => chat::post(db, t, a, id, target, input),
            Self::Edit(message, body) => {
                chat::update(db, t, a, (id, message), target, chat::Action::Edit(body))
            }
            Self::Topic(input) => chat::topics::create(db, t, a, id, target, input),
        }
    }
    fn payload(&self, member: i64, channel: u32, instance: &str) -> Value {
        let (action, text, title) = match self {
            Self::Send(m) => ("message.send", m.body.text.as_str(), ""),
            Self::Edit(_, d) => ("message.edit", d.text.as_str(), ""),
            Self::Topic(t) => (
                "topic.create",
                t.post.as_ref().map_or("", |m| m.body.text.as_str()),
                t.title.as_str(),
            ),
        };
        json!({"member":member,"instance":instance,"channel":channel,"action":action,"text":text,"title":title})
    }
}

fn jobs(db: &Connection, instance: Option<&str>) -> Result<Vec<Job>> {
    let mut stmt = db.prepare_cached(
        "SELECT e.id FROM extensions e JOIN plugins p USING(id)
        WHERE e.enabled AND json_array_length(p.manifest,'$.hooks')>0 ORDER BY e.created_at,e.id",
    )?;
    let mut selected = Vec::new();
    for id in stmt.query_map([], |r| r.get(0))? {
        let job = match Job::load(db, id?) {
            Ok(j) => j,
            Err(e) if e.status.is_client_error() => continue,
            Err(e) => return Err(e),
        };
        let p = &job.principal;
        let hooks = &job.manifest.hooks;
        if let Some(key) = instance {
            if !hooks
                .iter()
                .any(|v| matches!(v, Hook::CheckCustomPermission | Hook::BeforeMessageSend))
                || !p.sponsor.permissions.contains(P::MESSAGES_MODERATE)
            {
                continue;
            }
            let channel = match p.access(db, key, P::empty()) {
                Ok(n) => n,
                Err(e) if e.status.is_client_error() => continue,
                Err(e) => return Err(e),
            };
            if !super::rights(db, p.sponsor.id, channel)?
                .permissions
                .contains(P::MESSAGES_MODERATE)
            {
                continue;
            }
        } else if !hooks.contains(&Hook::ResolveClientConfig)
            || !p.sponsor.permissions.contains(P::CONFIG_PUBLISH)
        {
            continue;
        }
        selected.push(job);
    }
    Ok(selected)
}

pub(super) struct Review {
    job: Job,
    context: Value,
}
impl Review {
    fn signature(&self) -> (i64, i64, bool, &Value) {
        (
            self.job.principal.id,
            self.job.principal.revision,
            self.job.tripped,
            &self.context,
        )
    }
}
fn reviewers(
    db: &Connection,
    t: i64,
    a: &Actor,
    id: u32,
    target: &chat::Target,
    op: &Submission,
) -> Result<(String, Vec<Review>)> {
    if !db
        .prepare_cached("SELECT 1 FROM extensions WHERE kind='wasm' AND enabled LIMIT 1")?
        .exists([])?
    {
        return Ok(Default::default());
    }
    let Some(instance) =
        chat::review_instance(db, t, a, id, target, matches!(op, Submission::Topic(_)))?
    else {
        return Ok(Default::default());
    };
    let checks = review_list(db, &instance, a.id)?;
    Ok((instance, checks))
}
pub(super) fn review_list(db: &Connection, instance: &str, author: i64) -> Result<Vec<Review>> {
    let mut result = Vec::new();
    for job in jobs(db, Some(instance))? {
        let context = host::context(db, &job.principal, Some(author))?;
        result.push(Review { job, context });
    }
    Ok(result)
}
pub(super) fn unchanged(old: &[Review], live: &[Review]) -> bool {
    old.iter()
        .map(Review::signature)
        .eq(live.iter().map(Review::signature))
}

pub(super) async fn screen(service: &Service, checks: &[Review], body: Value) -> Result<()> {
    let permission = json!({"member":body["member"],"channel":body["channel"],"instance":body["instance"],"action":body["action"]});
    for check in checks {
        for (hook, name, payload) in [
            (
                Hook::CheckCustomPermission,
                "check_custom_permission",
                &permission,
            ),
            (Hook::BeforeMessageSend, "before_message_send", &body),
        ] {
            if check.job.manifest.hooks.contains(&hook)
                && !verdict(service, check, name, payload).await?
            {
                return Err(Error::new(
                    axum::http::StatusCode::FORBIDDEN,
                    "plugin_denied",
                ));
            }
        }
    }
    Ok(())
}

async fn verdict(s: &Service, review: &Review, hook: &str, data: &Value) -> Result<bool> {
    let p = &review.job.principal;
    let result = review
        .job
        .invoke(
            s,
            hook,
            data,
            review.context.clone(),
            Duration::from_millis(20),
        )
        .await
        .and_then(|call| {
            if call.output.settings.is_some()
                || !call.output.commands.is_empty()
                || call.output.allow.is_none()
            {
                Err(Error::bad("plugin_output"))
            } else {
                Ok(call)
            }
        });
    match result {
        Ok(call) => {
            let approved = call.output.allow == Some(true);
            report(s, p.id, p.revision, call).await?;
            Ok(approved)
        }
        Err(e) => {
            worker::failure(s, p.id, p.revision, e).await;
            Err(Error::conflict("plugin_unavailable"))
        }
    }
}
async fn report(s: &Service, id: i64, rev: i64, call: Invocation) -> Result<()> {
    s.write(move |db, t| {
        let job = Job::load(db, id)?;
        if job.principal.revision != rev || job.tripped {
            return Err(CHANGED);
        }
        worker::success(db, t, id, &call)
    })
    .await
}

impl Service {
    pub(crate) async fn submit(
        &self,
        key: Bearer,
        channel: u32,
        target: chat::Target,
        op: Submission,
    ) -> Result<Json<Value>> {
        // With no matching rules use the existing single transaction.
        enum Step {
            Saved(Value),
            Review(Box<(i64, String, Vec<Review>, chat::Target, Submission)>),
        }
        let hash = key.0.clone();
        let unmetered = self.unmetered_members;
        let stage = self
            .write(move |db, t| {
                let a = auth::member(db, t, &hash, unmetered)?;
                let (key, checks) = reviewers(db, t, &a, channel, &target, &op)?;
                if checks.is_empty() {
                    return op.apply(db, t, &a, channel, target).map(Step::Saved);
                }
                Ok(Step::Review(Box::new((a.id, key, checks, target, op))))
            })
            .await?;
        let (member, instance, checks, target, op) = match stage {
            Step::Saved(data) => return Ok(Json(data)),
            Step::Review(input) => *input,
        };
        let body = op.payload(member, channel, &instance);
        screen(self, &checks, body).await?;
        self.edit(key, move |db, t, a| {
            let (live, now) = reviewers(db, t, a, channel, &target, &op)?;
            if instance != live || member != a.id || !unchanged(&checks, &now) {
                return Err(CHANGED);
            }
            op.apply(db, t, a, channel, target)
        })
        .await
    }

    pub(crate) async fn configured_snapshot(
        &self,
        key: Bearer,
        draft: Option<config::Preview>,
    ) -> Result<config::Resolved> {
        let hash = key.0.clone();
        let preview = draft.is_some();
        let unmetered = self.unmetered_members;
        let (mut view, jobs) = self
            .read(move |db, t| {
                let a = auth::member(db, t, &hash, unmetered)?;
                let view = match draft {
                    Some(input) => config::preview(db, t, &a, input)?,
                    None => config::snapshot(db, t, &a)?,
                };
                Ok((view, jobs(db, None)?))
            })
            .await?;
        for job in jobs.into_iter().filter(|job| !job.tripped) {
            let (id, rev) = (job.principal.id, job.principal.revision);
            let prior = view.snapshot.clone();
            let who = view.who.clone();
            let data = json!({"member":who.id,"settings":prior.settings});
            let hash = key.0.clone();
            let patched = async {
                let call = job
                    .invoke(
                        self,
                        "resolve_client_config",
                        &data,
                        json!({}),
                        Duration::from_millis(20),
                    )
                    .await?;
                if !call.output.commands.is_empty() || call.output.allow.is_some() {
                    return Err(Error::bad("plugin_output"));
                }
                let apply = move |db: &Connection, t: i64| {
                    let a = auth::authenticate(db, t, &hash)?;
                    if preview {
                        a.require(P::CONFIG_PUBLISH)?;
                        if a.id != who.id {
                            a.require(P::MEMBERS_VIEW | P::USERS_MANAGE)?;
                        }
                    }
                    let live = Job::load(db, id)?;
                    if live.tripped
                        || live.principal.revision != rev
                        || !live
                            .principal
                            .sponsor
                            .permissions
                            .contains(P::CONFIG_PUBLISH)
                    {
                        return Err(CHANGED);
                    }
                    let next = match &call.output.settings {
                        Some(settings) => config::overlay(db, &who, &prior, settings)?,
                        None => prior,
                    };
                    if !preview {
                        worker::success(db, t, id, &call)?;
                    }
                    Ok(next)
                };
                if preview {
                    self.read(apply).await
                } else {
                    self.write(apply).await
                }
            }
            .await;
            match patched {
                Ok(next) => view.snapshot = next,
                Err(e)
                    if matches!(
                        e.status,
                        axum::http::StatusCode::UNAUTHORIZED | axum::http::StatusCode::FORBIDDEN
                    ) =>
                {
                    return Err(e);
                }
                Err(e) if !preview => worker::failure(self, id, rev, e).await,
                Err(_) => (),
            }
        }
        Ok(view)
    }
}
