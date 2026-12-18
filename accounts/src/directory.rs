//! Member-visible channel labels and administrator-owned list layout.
//! Actual channels and membership are always supplied by the native voice ACL.
use crate::{
    Error, Result, events,
    policy::{Actor, Permissions as P},
    rich::{emoji, multiline},
    security::valid_text,
};
use rble_protocol::chat::{Channel, Directory, Layout, Listing, Mode, Profile};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeChannel {
    pub id: u32,
    pub instance: String,
    pub name: String,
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
        if c.instance.len() != 32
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
            dirty |= db.execute("INSERT INTO channels(server,channel,instance,native_name) VALUES(?,?,?,?)
                ON CONFLICT(instance) DO UPDATE SET native_name=excluded.native_name
                WHERE channels.server=excluded.server AND channels.channel=excluded.channel AND channels.native_name<>excluded.native_name",
                params![server,c.id,c.instance,c.name])? > 0;
        }
    }
    if dirty && server == 1 {
        changed(db, now, None)?;
    }
    Ok(json!({"ok":true}))
}

fn mode(only: bool) -> Mode {
    if only { Mode::VoiceOnly } else { Mode::Mixed }
}

pub fn channel(db: &Connection, instance: &str) -> Result<Channel> {
    Ok(db.query_row(
        "SELECT channel,profile_revision,nickname,avatar,announcement,description,voice_only
        FROM channels WHERE instance=? AND server=1 AND NOT archived",
        [instance],
        |r| {
            Ok(Channel {
                id: r.get(0)?,
                instance: instance.into(),
                profile: Profile {
                    revision: r.get(1)?,
                    nickname: r.get(2)?,
                    avatar: r.get(3)?,
                    announcement: r.get(4)?,
                    description: r.get(5)?,
                    mode: mode(r.get(6)?),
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
    if db.execute("UPDATE channels SET nickname=?,avatar=?,announcement=?,description=?,voice_only=?,
        profile_revision=profile_revision+1,revision=revision+1 WHERE instance=? AND profile_revision=?",
        params![i.nickname,i.avatar,i.announcement,i.description,i.mode==Mode::VoiceOnly,key,i.revision])?==0 {
        return Err(Error::conflict("channel_changed"))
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

pub fn list(db: &Connection, now: i64, actor: &Actor, admin: bool) -> Result<Value> {
    if admin {
        actor.require(P::CHANNELS_MANAGE)?;
    } else if !db
        .prepare(
            "SELECT 1 FROM voice_sessions WHERE parent_session=? AND account=? AND server=1
        AND instance IS NOT NULL AND last_seen>?",
        )?
        .exists(params![actor.session, actor.id, now - 5])?
    {
        return Err(Error::conflict("voice_required"));
    }
    let mut stmt = db.prepare(
        "SELECT channel,instance,native_name,nickname,avatar,voice_only
        FROM channels WHERE server=1 AND NOT archived ORDER BY channel",
    )?;
    let mut channels = Vec::new();
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let id: u32 = r.get(0)?;
        if !admin
            && !crate::policy::resolve(
                db,
                actor.id,
                String::new(),
                &[("server", 1), ("channel", id.into())],
            )?
            .permissions
            .contains(P::CHANNEL_VIEW)
        {
            continue;
        }
        channels.push(Listing {
            id,
            instance: r.get(1)?,
            name: r.get(2)?,
            nickname: r.get(3)?,
            avatar: r.get(4)?,
            mode: mode(r.get(5)?),
        });
    }
    let visible: HashSet<_> = channels.iter().map(|c| &c.instance).collect();
    let mut layout = load_layout(db)?;
    layout.default_channel = layout.default_channel.filter(|key| visible.contains(key));
    for section in &mut layout.sections {
        section.channels.retain(|key| visible.contains(key));
    }
    Ok(json!(Directory { layout, channels }))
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
        && !exists.exists([key])?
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
