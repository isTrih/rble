//! A direct conversation has exactly two active participants. It shares
//! message storage, not directory visibility, admin rights or voice ACLs.
use super::Room;
use crate::{
    Error, Result,
    policy::{self, Actor, Permissions as P},
};
use rble_protocol::chat::{Access, Channel, Direct, Listing, Mode, Preview, Profile};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

pub(crate) const FIRST_DIRECT: u32 = 2_100_000_000;

// The caller has a live session. Verify the other participant on every
// request and WebSocket replay. No administrator bypasses the pair check.
const PAIR: &str = " FROM direct_pairs d
    JOIN channels c ON c.instance=d.instance AND c.server=0 AND NOT c.archived
    JOIN accounts a ON a.id=CASE WHEN d.low=?1 THEN d.high ELSE d.low END";
const PARTICIPANT: &str = " WHERE (d.low=?1 OR d.high=?1) AND NOT a.disabled";

pub(super) fn current(
    db: &Connection,
    actor: &Actor,
    id: u32,
    expected: Option<&str>,
) -> Result<Room> {
    let key = expected.ok_or(Error::NOT_FOUND)?;
    let (name, revision, peer_read) = db
        .prepare_cached(&format!(
            "SELECT a.nickname,c.revision,(SELECT message FROM channel_reads
          WHERE account=a.id AND instance=d.instance) {PAIR} {PARTICIPANT} AND c.channel=?2 AND c.instance=?3"
        ))?
        .query_row(params![actor.id, id, key], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
    let p = policy::resolve(db, actor.id, String::new(), &[("server", 1)])?.permissions;
    let send = p.contains(P::MESSAGES_SEND);
    Ok(Room {
        channel: Channel {
            icon_upload_id: None,
            id,
            instance: key.into(),
            profile: Profile {
                nickname: name,
                mode: Mode::Direct,
                revision: 1,
                ..Default::default()
            },
        },
        revision,
        peer_read,
        mass_mentions: false,
        guarded: true,
        access: Access {
            send,
            upload: send && p.contains(P::MEDIA_UPLOAD),
            ..Default::default()
        },
    })
}

pub(crate) fn is_private(db: &Connection, key: &str) -> Result<bool> {
    Ok(db
        .prepare_cached("SELECT 1 FROM channels WHERE instance=? AND server=0")?
        .exists([key])?)
}

fn items(db: &Connection, now: i64, account: i64, one: Option<&str>) -> Result<Vec<Direct>> {
    let sql = format!(
        "SELECT c.channel,c.instance,a.nickname,last.summary,
       (SELECT count(*) FROM (SELECT 1 FROM messages m WHERE m.instance=d.instance
         AND m.author=a.id AND m.content IS NOT NULL AND m.id>coalesce(
           (SELECT message FROM channel_reads WHERE account=?1 AND instance=d.instance),0)
         LIMIT 100)),
       last.id,last.created_at,sender.nickname,a.id,
       json_type(a.metadata,'$._rble_away') IS 'true'
       {PAIR}
       LEFT JOIN messages last ON last.id=(SELECT m.id FROM messages m WHERE m.instance=d.instance
         AND m.content IS NOT NULL ORDER BY m.id DESC LIMIT 1)
       LEFT JOIN accounts sender ON sender.id=last.author
       {PARTICIPANT} AND (?2 IS NULL OR d.instance=?2)
       AND (CASE WHEN d.low=?1 THEN d.opened_low ELSE d.opened_high END OR
          EXISTS(SELECT 1 FROM messages WHERE instance=d.instance))
       ORDER BY last.id DESC,c.channel DESC"
    );
    let mut stmt = db.prepare_cached(&sql)?;
    let mut list: Vec<Direct> = stmt
        .query_map(params![account, one], |r| {
            Ok(Direct {
                room: Listing {
                    icon_upload_id: None,
                    id: r.get(0)?,
                    instance: r.get(1)?,
                    name: r.get(2)?,
                    nickname: String::new(),
                    avatar: String::new(),
                    mode: Mode::Direct,
                },
                preview: Preview {
                    can_browse: true,
                    peer_id: Some(r.get(8)?),
                    peer_away: r.get(9)?,
                    latest: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    unread: r.get(4)?,
                    latest_id: r.get::<_, Option<i64>>(5)?.unwrap_or_default(),
                    latest_at: r.get::<_, Option<i64>>(6)?.unwrap_or_default(),
                    latest_by: r.get::<_, Option<String>>(7)?.unwrap_or_default(),
                    ..Default::default()
                },
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let portraits =
        crate::cosmetics::portraits(db, now, list.iter().filter_map(|d| d.preview.peer_id))?;
    for direct in &mut list {
        direct.preview.portrait = direct
            .preview
            .peer_id
            .and_then(|id| portraits.get(&id).cloned());
    }
    Ok(list)
}
pub(crate) fn list(db: &Connection, now: i64, actor: &Actor) -> Result<Vec<Direct>> {
    items(db, now, actor.id, None)
}

/// Runs under the normal immediate writer transaction. Simultaneous calls
/// in opposite directions must return one instance, including after a restart.
pub(crate) fn open(db: &Connection, now: i64, actor: &Actor, peer: i64) -> Result<Value> {
    if peer == actor.id
        || !db
            .prepare_cached("SELECT 1 FROM accounts WHERE id=? AND NOT disabled")?
            .exists([peer])?
    {
        return Err(Error::NOT_FOUND);
    }
    let (low, high) = (actor.id.min(peer), actor.id.max(peer));
    let prior: Option<String> = db
        .prepare_cached("SELECT instance FROM direct_pairs WHERE low=? AND high=?")?
        .query_row(params![low, high], |r| r.get(0))
        .optional()?;
    let key = if let Some(key) = prior {
        db.execute(
            "UPDATE direct_pairs SET opened_low=opened_low OR low=?1,
            opened_high=opened_high OR high=?1 WHERE instance=?2",
            params![actor.id, key],
        )?;
        key
    } else {
        policy::resolve(db, actor.id, String::new(), &[("server", 1)])?
            .require(P::MESSAGES_SEND)?;
        if !actor.unmetered
            && db.query_row(
                "SELECT count(*) FROM direct_pairs WHERE opened_by=? AND created_at>?",
                params![actor.id, now - 60],
                |r| r.get::<_, i64>(0),
            )? >= 20
        {
            return Err(Error::RATE);
        }
        let number: i64 = db.query_row(
            "SELECT coalesce(max(channel)+1,?) FROM channels WHERE server=0",
            [FIRST_DIRECT],
            |r| r.get(0),
        )?;
        if number > i64::from(i32::MAX)
            || db
                .prepare_cached("SELECT 1 FROM channels WHERE server=1 AND channel=?")?
                .exists([number])?
        {
            return Err(Error::conflict("channel_limit"));
        }
        let key = format!("{:032x}", rand::random::<u128>());
        db.execute(
            "INSERT INTO channels(instance,server,channel) VALUES(?,0,?)",
            params![key, number],
        )?;
        db.execute("INSERT INTO direct_pairs(instance,low,high,opened_by,created_at,opened_low,opened_high)
            VALUES(?,?,?,?,?,?,?)",params![key,low,high,actor.id,now,actor.id==low,actor.id==high])?;
        key
    };
    // Opening an empty conversation should not notify the other member.
    Ok(json!(
        items(db, now, actor.id, Some(&key))?
            .pop()
            .ok_or(Error::NOT_FOUND)?
    ))
}
