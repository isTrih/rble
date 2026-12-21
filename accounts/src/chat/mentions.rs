//! Explicit, stable mention IDs. Only the server supplies labels and recipients.
//! Code and hyperlink text never produce notifications.
use super::{Room, by_key};
use crate::{
    Error, Result,
    policy::{self, Actor, Permissions as P},
    rich,
    security::valid_text,
};
use rble_protocol::chat::{Draft, Mention, Mode, Run, TargetChoice};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Search {
    q: String,
    instance: Option<String>,
}

pub(crate) fn search(db: &Connection, now: i64, a: &Actor, query: Search) -> Result<Value> {
    let q = query.q.trim();
    if !valid_text(q, 64) {
        return Err(Error::bad("invalid_query"));
    }
    let mut choices = Vec::new();
    let room = query
        .instance
        .as_deref()
        .map(|k| by_key(db, now, a, k))
        .transpose()?;
    if let Some(r) = &room {
        if !r.access.send || r.channel.profile.mode == Mode::Direct {
            return Err(Error::FORBIDDEN);
        }
        if r.mass_mentions {
            if q.is_empty() || "全员".contains(q) || "everyone".contains(&q.to_ascii_lowercase())
            {
                choices.push(TargetChoice {
                    portrait: None,
                    target: Mention::Everyone,
                    name: "全员".into(),
                });
            }
            let mut roles = db.prepare_cached(
                "SELECT id,name FROM roles WHERE id<>1
                AND instr(lower(name),lower(?))>0 ORDER BY priority DESC,id LIMIT 12",
            )?;
            for row in roles.query_map([q], |r| {
                Ok(TargetChoice {
                    portrait: None,
                    target: Mention::Role(r.get(0)?),
                    name: r.get(1)?,
                })
            })? {
                choices.push(row?);
            }
        }
    }
    // No logins, device identifiers, roles of other members, or network details.
    let mut members = db.prepare_cached(
        "SELECT id,nickname FROM accounts WHERE NOT disabled AND id<>?1
        AND (instr(lower(nickname),lower(?2))>0 OR CAST(id AS TEXT)=?2)
        ORDER BY CAST(id AS TEXT)=?2 DESC,lower(nickname)=lower(?2) DESC,
        EXISTS(SELECT 1 FROM voice_sessions v WHERE v.account=accounts.id AND v.server=1
            AND v.instance=?3 AND v.last_seen>?4 AND v.joined_at IS NOT NULL) DESC,
        nickname COLLATE NOCASE,id LIMIT 256",
    )?;
    let mut count = 0;
    for row in members.query_map(params![a.id, q, query.instance, now - 5], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
    })? {
        let (id, name) = row?;
        if let Some(r) = &room
            && !eligible(db, now, r, id)?
        {
            continue;
        }
        choices.push(TargetChoice {
            portrait: None,
            target: Mention::Member(id),
            name,
        });
        count += 1;
        if count == 32 {
            break;
        }
    }
    let portraits = crate::cosmetics::portraits(
        db,
        now,
        choices.iter().filter_map(|c| match c.target {
            Mention::Member(id) => Some(id),
            _ => None,
        }),
    )?;
    for choice in &mut choices {
        if let Mention::Member(id) = choice.target {
            choice.portrait = portraits.get(&id).cloned();
        }
    }
    Ok(json!(choices))
}

const BAD: Error = Error::bad("invalid_mention");
fn parse(token: &str) -> Result<Mention> {
    if token == "all" {
        return Ok(Mention::Everyone);
    }
    let (kind, num) = token.split_once(':').ok_or(BAD)?;
    let id = num.parse::<i64>().map_err(|_| BAD)?;
    if id <= 0 || id.to_string() != num {
        return Err(BAD);
    }
    match kind {
        "member" => Ok(Mention::Member(id)),
        "role" if id != 1 => Ok(Mention::Role(id)),
        _ => Err(BAD),
    }
}

fn eligible(db: &Connection, now: i64, room: &Room, id: i64) -> Result<bool> {
    if room.guarded && !db.prepare_cached(
        "SELECT 1 FROM voice_sessions WHERE account=? AND server=1 AND instance=? AND last_seen>? AND joined_at IS NOT NULL"
    )?.exists(params![id,room.channel.instance,now-5])?{return Ok(false)}
    let permissions = policy::resolve(
        db,
        id,
        String::new(),
        &[("server", 1), ("channel", room.channel.id.into())],
    )?
    .permissions;
    Ok(permissions.contains(P::CHANNEL_VIEW)
        && (!room.guarded || permissions.contains(P::VOICE_CONNECT)))
}

fn label(db: &Connection, now: i64, room: &Room, target: Mention) -> Result<String> {
    if room.channel.profile.mode == Mode::Direct {
        return Err(BAD);
    }
    match target {
        Mention::Member(id) if !eligible(db, now, room, id)? => Err(Error::NOT_FOUND),
        Mention::Member(id) => Ok(db
            .prepare_cached("SELECT nickname FROM accounts WHERE id=? AND NOT disabled")?
            .query_row([id], |r| r.get(0))?),
        _ if !room.mass_mentions => Err(Error::FORBIDDEN),
        Mention::Role(id) => Ok(db
            .prepare_cached("SELECT name FROM roles WHERE id=?")?
            .query_row([id], |r| r.get(0))?),
        Mention::Everyone => Ok("全员".into()),
    }
}

pub(super) fn normalize(
    db: &Connection,
    now: i64,
    room: &Room,
    body: Draft,
    card: Option<rble_protocol::chat::Card>,
) -> Result<(String, String, BTreeSet<Mention>)> {
    let mut recipients = BTreeSet::new();
    let (content, summary) = rich::normalize_with(body, card, |runs| {
        let mut count = 0;
        for run in std::mem::take(runs) {
            if run.code || run.url.is_some() || !run.text.contains("@{") {
                runs.push(run);
                continue;
            }
            let mut rest = run.text.as_str();
            while let Some((before, after)) = rest.split_once("@{") {
                let Some((token, tail)) = after.split_once('}') else {
                    break;
                };
                count += 1;
                if count > 12 {
                    return Err(Error::bad("mention_limit"));
                }
                let target = parse(token)?;
                let name = label(db, now, room, target)?;
                recipients.insert(target);
                if !before.is_empty() {
                    runs.push(Run {
                        text: before.into(),
                        ..run.clone()
                    });
                }
                runs.push(Run {
                    text: format!("@{name}"),
                    mention: Some(target),
                    ..run.clone()
                });
                rest = tail;
            }
            if !rest.is_empty() {
                runs.push(Run {
                    text: rest.into(),
                    ..run
                });
            }
        }
        Ok(())
    })?;
    Ok((content, summary, recipients))
}

/// One recipient row even when the same account is selected directly, by
/// role and by @everyone. Edits cannot re-notify an already read message.
pub(super) fn index(
    db: &Connection,
    now: i64,
    room: &Room,
    id: i64,
    topic: Option<i64>,
    author: i64,
    targets: BTreeSet<Mention>,
) -> Result<()> {
    db.execute("DELETE FROM message_mentions WHERE message=?", [id])?;
    if targets.is_empty() {
        return Ok(());
    }
    let key = &room.channel.instance;
    let mut notified = BTreeSet::new();
    let mut insert = db.prepare_cached(
        "INSERT OR IGNORE INTO message_mentions(account,instance,message) VALUES(?,?,?)",
    )?;
    for target in targets {
        let (predicate, subject) = match target {
            Mention::Member(account) => ("a.id=?5", account),
            Mention::Role(role) => (
                "a.id IN (SELECT account FROM user_roles WHERE role=?5)",
                role,
            ),
            Mention::Everyone => ("?5=0", 0),
        };
        let sql = format!(
            "SELECT a.id FROM accounts a WHERE {predicate} AND NOT a.disabled AND a.id<>?3
            AND ?2>coalesce(CASE WHEN ?4 IS NULL THEN
              (SELECT message FROM channel_reads WHERE account=a.id AND instance=?1)
            ELSE (SELECT message FROM topic_reads WHERE account=a.id AND topic=?4) END,0)"
        );
        let mut stmt = db.prepare_cached(&sql)?;
        for entry in stmt.query_map(params![key, id, author, topic, subject], |r| {
            r.get::<_, i64>(0)
        })? {
            let user = entry?;
            if notified.insert(user) && eligible(db, now, room, user)? {
                insert.execute(params![user, key, id])?;
            }
        }
    }
    Ok(())
}

pub(crate) fn unread(db: &Connection, key: &str, account: i64) -> Result<(u32, Option<i64>)> {
    let mut stmt=db.prepare_cached("SELECT m.topic FROM message_mentions n JOIN messages m ON m.id=n.message
        WHERE n.account=? AND n.instance=? AND m.content IS NOT NULL ORDER BY n.message DESC LIMIT 100")?;
    let mut rows = stmt.query(params![account, key])?;
    let mut count = 0;
    let mut latest = None;
    while let Some(row) = rows.next()? {
        if count == 0 {
            latest = row.get(0)?;
        }
        count += 1;
    }
    Ok((count, latest))
}
