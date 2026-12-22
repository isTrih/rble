//! Member-visible channel labels and administrator-owned list layout.
//! Mixed rooms inherit native restrictions. Forums are account-service only.
use crate::{
    Error, Result, events,
    policy::{Actor, Permissions as P},
    rich::{emoji, multiline},
    security::valid_text,
};
use rble_protocol::chat::{
    Channel, Community, Directory, Layout, Listing, Mode, Occupant, Preview, Profile,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

// Reserved upper range. Fits signed 32-bit native toolkit controls.
pub const FIRST_FORUM: u32 = 2_000_000_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeChannel {
    pub id: u32,
    pub instance: String,
    pub name: String,
    #[serde(default = "guarded")]
    pub native_guard: bool,
}
fn guarded() -> bool {
    true
}
pub fn changed(db: &Connection, now: i64, actor: Option<i64>) -> Result<()> {
    events::record(db, now, actor, "directory.changed", 0, None, json!({}))
}

pub fn sync(
    db: &Connection,
    now: i64,
    server: u32,
    channels: Vec<NativeChannel>,
    removed: bool,
) -> Result<Value> {
    if channels.len() > 32 || server == 0 {
        return Err(Error::bad("invalid_directory"));
    }
    let mut dirty = false;
    for c in channels {
        if c.id >= FIRST_FORUM
            || c.instance.len() != 32
            || !c.instance.bytes().all(|b| b.is_ascii_hexdigit())
            || !valid_text(&c.name, 128)
        {
            return Err(Error::bad("invalid_channel"));
        }
        // Ignore an out-of-order creation notice for an already retired room.
        if db
            .prepare_cached("SELECT 1 FROM channels WHERE instance=? AND archived")?
            .exists([&c.instance])?
        {
            continue;
        }
        let retired = if removed {
            db.execute("UPDATE channels SET archived=1 WHERE server=? AND instance=? AND channel=? AND NOT archived",
                params![server,c.instance,c.id])?
        } else {
            db.execute("UPDATE channels SET archived=1 WHERE server=? AND channel=? AND instance<>? AND NOT archived",
                params![server,c.id,c.instance])?
        };
        if retired > 0 {
            dirty = true;
            if server == 1 {
                db.execute(
                    "DELETE FROM permission_overrides WHERE scope='channel' AND resource=?",
                    [c.id],
                )?;
            }
        }
        if !removed {
            dirty |= db.execute("INSERT INTO channels(server,channel,instance,native_name,native_guard) VALUES(?,?,?,?,?)
                ON CONFLICT(instance) DO UPDATE SET native_name=excluded.native_name,native_guard=excluded.native_guard
                WHERE channels.server=excluded.server AND channels.channel=excluded.channel AND NOT channels.forum
                AND (channels.native_name<>excluded.native_name OR channels.native_guard<>excluded.native_guard)",
                params![server,c.id,c.instance,c.name,c.native_guard])? > 0;
        }
    }
    if dirty && server == 1 {
        changed(db, now, None)?;
    }
    Ok(json!({"ok":true}))
}

fn mode(only: bool, forum: bool) -> Mode {
    if forum {
        Mode::Forum
    } else if only {
        Mode::VoiceOnly
    } else {
        Mode::Mixed
    }
}

pub fn channel(db: &Connection, instance: &str) -> Result<Channel> {
    Ok(db.query_row(
        "SELECT channel,profile_revision,nickname,avatar,announcement,description,voice_only,forum,
        (SELECT upload_id FROM channel_icons i WHERE i.instance=channels.instance)
        FROM channels WHERE instance=? AND server=1 AND NOT archived",
        [instance],
        |r| {
            Ok(Channel {
                icon_upload_id: r.get(8)?,
                id: r.get(0)?,
                instance: instance.into(),
                profile: Profile {
                    icon_upload_id: None,
                    revision: r.get(1)?,
                    nickname: r.get(2)?,
                    avatar: r.get(3)?,
                    announcement: r.get(4)?,
                    description: r.get(5)?,
                    mode: mode(r.get(6)?, r.get(7)?),
                },
            })
        },
    )?)
}

pub fn configure(
    db: &Connection,
    now: i64,
    actor: &Actor,
    key: String,
    mut i: Profile,
) -> Result<Value> {
    actor.require(P::CHANNELS_MANAGE)?;
    i.nickname = i.nickname.trim().into();
    if !valid_text(&i.nickname, 48)
        || !emoji(&i.avatar)
        || !multiline(&i.announcement, 512)
        || !multiline(&i.description, 1024)
    {
        return Err(Error::bad("invalid_channel"));
    }
    let current = channel(db, &key)?;
    if i.mode == Mode::Direct || (current.profile.mode == Mode::Forum) != (i.mode == Mode::Forum) {
        return Err(Error::bad("invalid_channel_type"));
    }
    if let Some(upload) = i.icon_upload_id
        && upload != 0
        && Some(upload) != current.icon_upload_id
    {
        // A confirmed upload is not a capability to attach it to another
        // channel or reuse another administrator's private draft.
        if !db
            .prepare_cached(
                "SELECT 1 FROM upload_intents
             WHERE id=? AND owner=? AND state='confirmed' AND destination LIKE 'private/%'
             AND json_extract(request,'$.purpose')='channel_icon'
             AND json_extract(request,'$.channel')=?",
            )?
            .exists(params![upload, actor.id, key])?
        {
            return Err(Error::NOT_FOUND);
        }
    }
    if db.execute("UPDATE channels SET nickname=?,avatar=?,announcement=?,description=?,voice_only=?,
        profile_revision=profile_revision+1,revision=revision+1 WHERE instance=? AND profile_revision=?",
        params![i.nickname,i.avatar,i.announcement,i.description,i.mode==Mode::VoiceOnly,key,i.revision])?==0 {
        return Err(Error::conflict("channel_changed"))
    }
    match i.icon_upload_id {
        None => {}
        Some(0) => {
            db.execute("DELETE FROM channel_icons WHERE instance=?", [&key])?;
        }
        Some(upload) => {
            db.execute(
                "INSERT INTO channel_icons(instance,upload_id) VALUES(?,?)
                ON CONFLICT(instance) DO UPDATE SET upload_id=excluded.upload_id",
                params![key, upload],
            )?;
        }
    }
    events::record(
        db,
        now,
        Some(actor.id),
        "channel.updated",
        current.id.into(),
        None,
        json!({}),
    )?;
    changed(db, now, Some(actor.id))?;
    Ok(json!(channel(db, &key)?))
}

pub(crate) fn can_read_icon(db: &Connection, now: i64, actor: &Actor, upload: i64) -> Result<bool> {
    let selected:Option<(u32,String,bool)>=db.prepare_cached(
        "SELECT c.channel,c.instance,c.native_guard FROM channel_icons i JOIN channels c USING(instance)
        WHERE i.upload_id=? AND c.server=1 AND NOT c.archived"
    )?.query_row([upload],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
    let Some((id, key, guard)) = selected else {
        return Ok(false);
    };
    // A picture follows directory visibility, including in voice-only rooms.
    Ok(actor.permissions.contains(P::CHANNELS_MANAGE)
        || gate(db, now, actor, id, &key, guard)?
            .permissions
            .contains(P::CHANNEL_VIEW))
}

pub(crate) fn withdraw_icon(db: &Connection, now: i64, actor: &Actor, upload: i64) -> Result<()> {
    let instance: Option<String> = db
        .query_row(
            "DELETE FROM channel_icons WHERE upload_id=? RETURNING instance",
            [upload],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(key) = instance {
        db.execute("UPDATE channels SET profile_revision=profile_revision+1,revision=revision+1 WHERE instance=?",[key])?;
        changed(db, now, Some(actor.id))?;
    }
    Ok(())
}

fn load_layout(db: &Connection) -> Result<Layout> {
    let (revision, default_channel, sections): (i64, Option<String>, String) = db.query_row(
        "SELECT revision,default_instance,sections FROM channel_layout WHERE server=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    Ok(Layout {
        revision,
        default_channel,
        sections: serde_json::from_str(&sections)?,
    })
}

// No names or channel numbers leave the outbox. Delivery rechecks the
// current ACL; a restricted room cannot be inferred from presence events.
pub fn presence_changed(db: &Connection, now: i64, instance: &str) -> Result<()> {
    db.execute(
        "INSERT INTO outbox(event_id,type,occurred_at,aggregate_type,aggregate_id,
        aggregate_revision,request_id,payload,channel_instance)
        VALUES(?,'presence.changed',?,'presence',0,0,?,'{}',?)",
        params![
            crate::security::random_key(),
            now,
            crate::security::random_key(),
            instance
        ],
    )?;
    Ok(())
}

pub struct Gate {
    pub permissions: P,
    pub browse: bool,
    pub text: bool,
}
pub fn gate(
    db: &Connection,
    now: i64,
    actor: &Actor,
    id: u32,
    key: &str,
    guarded: bool,
) -> Result<Gate> {
    let native:Option<bool> = db.prepare_cached("SELECT can_text FROM voice_sessions
        WHERE parent_session=? AND server=1 AND instance=? AND account=? AND joined_at IS NOT NULL AND last_seen>?")?
        .query_row(params![actor.session,key,actor.id,now-5],|r|r.get(0)).optional()?;
    let permissions = crate::policy::resolve(
        db,
        actor.id,
        String::new(),
        &[("server", 1), ("channel", id.into())],
    )?
    .permissions;
    Ok(Gate {
        permissions,
        browse: !guarded || (native.is_some() && permissions.contains(P::VOICE_CONNECT)),
        text: native.unwrap_or(!guarded),
    })
}

fn preview(
    db: &Connection,
    now: i64,
    account: i64,
    c: &Listing,
    gate: Gate,
    announcement: String,
    description: String,
) -> Result<Preview> {
    let mut p = Preview {
        can_join: c.mode != Mode::Forum && gate.permissions.contains(P::VOICE_CONNECT),
        can_browse: gate.browse,
        ..Default::default()
    };
    if !gate.browse {
        return Ok(p);
    }
    p.announcement = announcement;
    p.description = description;
    if c.mode != Mode::Forum {
        p.members = db.prepare_cached(
            "SELECT v.account,a.nickname,v.link_quality,s.platform,json_type(a.metadata,'$._rble_away') IS 'true'
             FROM voice_sessions v JOIN accounts a ON a.id=v.account
             LEFT JOIN session_platforms s ON s.id=v.parent_session AND s.account=v.account
             WHERE v.server=1 AND v.instance=? AND v.joined_at IS NOT NULL AND v.last_seen>? AND NOT a.disabled
             ORDER BY a.nickname COLLATE NOCASE,v.account")?
            .query_map(params![c.instance, now-5], |r| Ok(Occupant {
                portrait: None,
                managed_mute: None,
                id: r.get(0)?,
                nickname: r.get(1)?,
                quality: r.get::<_,Option<String>>(2)?.and_then(|s|serde_json::from_str(&s).ok()),
                platform: r.get(3)?,
                away: r.get(4)?,
            }))?
            .collect::<rusqlite::Result<_>>()?;
    }
    if c.mode != Mode::VoiceOnly {
        // A withdrawn thread root hides its entire branch, including the
        // author's name, last activity and unread count.
        (p.latest, p.latest_id, p.latest_at, p.latest_by) = db
            .prepare_cached(
                "SELECT m.summary,m.id,m.created_at,a.nickname FROM messages m
                 JOIN accounts a ON a.id=m.author WHERE m.instance=?1 AND m.content IS NOT NULL
                 AND (m.topic IS NULL OR EXISTS(SELECT 1 FROM messages root
                    WHERE root.id=m.topic AND root.instance=?1 AND root.content IS NOT NULL))
                 ORDER BY m.id DESC LIMIT 1",
            )?
            .query_row([&c.instance], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()?
            .unwrap_or_default();
        (p.mentions, p.mention_topic) = crate::chat::mentions::unread(db, &c.instance, account)?;
        // Cap the badge without walking old scrollback on every invalidation.
        p.unread = db.prepare_cached("SELECT count(*) FROM (
            SELECT 1 FROM messages m WHERE m.instance=?1 AND m.author<>?2
            AND m.content IS NOT NULL AND m.topic IS NULL
            AND m.id>coalesce((SELECT message FROM channel_reads WHERE instance=?1 AND account=?2),0)
            AND (?3=0 OR NOT EXISTS(SELECT 1 FROM topic_reads WHERE topic=m.id AND account=?2))
            UNION ALL
            SELECT 1 FROM topics t JOIN messages root ON root.id=t.id
            LEFT JOIN topic_reads r ON r.topic=t.id AND r.account=?2
            JOIN messages m ON m.instance=t.instance AND m.topic=t.id AND m.id>coalesce(r.message,0)
            WHERE t.instance=?1 AND root.content IS NOT NULL AND t.last_message>coalesce(r.message,t.id)
            AND m.author<>?2 AND m.content IS NOT NULL LIMIT 100)")?
            .query_row(params![c.instance,account,c.mode==Mode::Forum],|r|r.get(0))?;
    }
    Ok(p)
}

fn load(
    db: &Connection,
    now: i64,
    actor: &Actor,
    admin: bool,
    detailed: bool,
) -> Result<Community> {
    if admin {
        actor.require(P::CHANNELS_MANAGE)?;
    }
    let mut stmt = db.prepare(
        "SELECT channel,instance,native_name,nickname,avatar,voice_only,forum,native_guard,announcement,description,
        (SELECT upload_id FROM channel_icons i WHERE i.instance=channels.instance)
        FROM channels WHERE server=1 AND NOT archived ORDER BY channel",
    )?;
    let mut channels = Vec::new();
    let mut previews = BTreeMap::new();
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let c = Listing {
            icon_upload_id: r.get(10)?,
            id: r.get(0)?,
            instance: r.get(1)?,
            name: r.get(2)?,
            nickname: r.get(3)?,
            avatar: r.get(4)?,
            mode: mode(r.get(5)?, r.get(6)?),
        };
        if !admin {
            // Older voice clients do not recognize text-only channel kinds.
            if !detailed && c.mode == Mode::Forum {
                continue;
            }
            let access = gate(db, now, actor, c.id, &c.instance, r.get(7)?)?;
            if !access.permissions.contains(P::CHANNEL_VIEW) {
                continue;
            }
            if detailed {
                previews.insert(
                    c.instance.clone(),
                    preview(db, now, actor.id, &c, access, r.get(8)?, r.get(9)?)?,
                );
            }
        }
        channels.push(c);
    }
    let visible: HashSet<_> = channels.iter().map(|c| &c.instance).collect();
    let mut layout = load_layout(db)?;
    layout.default_channel = layout.default_channel.filter(|key| visible.contains(key));
    for section in &mut layout.sections {
        section.channels.retain(|key| visible.contains(key));
    }
    Ok(Community {
        direct: Vec::new(),
        directory: Directory { layout, channels },
        previews,
    })
}

pub fn list(db: &Connection, now: i64, actor: &Actor, admin: bool) -> Result<Value> {
    Ok(json!(load(db, now, actor, admin, false)?.directory))
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Browse {
    inbox: bool,
}
pub fn community(db: &Connection, now: i64, actor: &Actor, query: Browse) -> Result<Value> {
    let mut view = load(db, now, actor, false, true)?;
    let ids: Vec<_> = view
        .previews
        .values()
        .flat_map(|p| p.members.iter().map(|m| m.id))
        .collect();
    let portraits = crate::cosmetics::portraits(db, now, ids.iter().copied())?;
    let controls = crate::policy::voice_controls(db, actor, &ids)?;
    for member in view.previews.values_mut().flat_map(|p| &mut p.members) {
        member.portrait = portraits.get(&member.id).cloned();
        member.managed_mute = controls.get(&member.id).copied();
    }
    if query.inbox {
        view.direct = crate::chat::direct::list(db, now, actor)?;
    }
    Ok(json!(view))
}

pub fn layout(db: &Connection, now: i64, actor: &Actor, mut i: Layout) -> Result<Value> {
    actor.require(P::CHANNELS_MANAGE)?;
    if i.sections.len() > 64 {
        return Err(Error::bad("invalid_layout"));
    }
    let mut seen = HashSet::new();
    let mut exists =
        db.prepare("SELECT 1 FROM channels WHERE server=1 AND instance=?1 AND NOT archived
            AND NOT EXISTS(SELECT 1 FROM channel_jobs WHERE instance=?1 AND state='pending' AND action='archive')")?;
    if let Some(key) = &i.default_channel
        && (!exists.exists([key])?
            || db
                .prepare("SELECT 1 FROM channels WHERE instance=? AND forum")?
                .exists([key])?)
    {
        return Err(Error::bad("invalid_default"));
    }
    for section in &mut i.sections {
        section.title = section.title.trim().to_string();
        if section.title.is_empty() || !valid_text(&section.title, 48) {
            return Err(Error::bad("invalid_section"));
        }
        for instance in &section.channels {
            if !seen.insert(instance) || !exists.exists([instance])? {
                return Err(Error::bad("invalid_layout"));
            }
        }
    }
    if db.execute("UPDATE channel_layout SET sections=?,default_instance=?,revision=revision+1 WHERE server=1 AND revision=?",
        params![serde_json::to_string(&i.sections)?,i.default_channel,i.revision])?==0 {
        return Err(Error::conflict("layout_changed"))
    }
    changed(db, now, Some(actor.id))?;
    Ok(json!(load_layout(db)?))
}
