//! A signed-in account has a directory even when there is no voice socket.
//! Only explicit user navigation can switch the selected conversation.
use super::{Emit, Update, room::Intent, timeline::Invalidation};
use rble_core::{
    Error, Result, Session,
    chat::{Community, Destination, Mention, Mode, Portrait, Preview, TargetChoice},
};
use serde::Serialize;
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::{
    sync::{mpsc, watch},
    time::sleep,
};

#[derive(Clone, Serialize)]
pub struct Choice {
    pub portrait: Option<Portrait>,
    pub member: Option<i64>,
    pub kind: &'static str,
    pub name: String,
    pub token: String,
}
impl From<TargetChoice> for Choice {
    fn from(item: TargetChoice) -> Self {
        let (member, kind) = match item.target {
            Mention::Member(id) => (Some(id), "member"),
            Mention::Role(_) => (None, "role"),
            Mention::Everyone => (None, "everyone"),
        };
        Self {
            member,
            portrait: item.portrait,
            kind,
            name: item.name,
            token: item.target.token(),
        }
    }
}

/// One debounced search per session. New keystrokes discard the old request
/// without joining the management queue or the current voice task.
pub(super) async fn search(
    session: &Session,
    emit: &Emit,
    mut input: watch::Receiver<Option<(u32, Option<String>, String)>>,
) -> Result<()> {
    while input.changed().await.is_ok() {
        let Some((request, instance, query)) = input.borrow_and_update().clone() else {
            continue;
        };
        let result = tokio::select! {
            changed=input.changed()=>{
                if changed.is_err(){return Ok(())}
                input.mark_changed();
                continue;
            }
            result=async{
                if !query.is_empty(){sleep(Duration::from_millis(160)).await}
                session.targets(instance.as_deref(),&query).await
            }=>result
        };
        let items = match result {
            Ok(items) => items.into_iter().map(Choice::from).collect(),
            Err(Error::Revoked) => return Err(Error::Revoked),
            Err(e) => {
                emit(Update::failure(&e));
                Vec::new()
            }
        };
        emit(Update::Targets { request, items });
    }
    Ok(())
}

#[derive(Clone, Serialize, PartialEq, Eq)]
pub struct Place {
    pub id: Option<u32>,
    pub instance: String,
    pub name: String,
    pub avatar: String,
    pub icon_upload_id: Option<i64>,
    pub mode: Mode,
    #[serde(flatten)]
    pub preview: Preview,
}

fn heading(name: &str) -> Place {
    Place {
        id: None,
        instance: String::new(),
        name: name.into(),
        avatar: String::new(),
        icon_upload_id: None,
        mode: Mode::Mixed,
        preview: Preview::default(),
    }
}

fn ordered(community: &Community) -> Vec<Place> {
    let mut items = Vec::new();
    let mut rest: BTreeMap<_, _> = community
        .directory
        .channels
        .iter()
        .map(|c| {
            (
                &c.instance,
                Place {
                    id: Some(c.id),
                    instance: c.instance.clone(),
                    name: if c.nickname.is_empty() {
                        &c.name
                    } else {
                        &c.nickname
                    }
                    .clone(),
                    avatar: c.avatar.clone(),
                    icon_upload_id: c.icon_upload_id,
                    mode: c.mode,
                    preview: community.previews[&c.instance].clone(),
                },
            )
        })
        .collect();
    for group in &community.directory.layout.sections {
        let mut visible = group
            .channels
            .iter()
            .filter_map(|key| rest.remove(key))
            .peekable();
        if visible.peek().is_some() {
            items.push(heading(&group.title));
            items.extend(visible);
        }
    }
    if !rest.is_empty() {
        items.push(heading(if items.is_empty() {
            "频道"
        } else {
            "其他频道"
        }));
    }
    items.extend(
        community
            .directory
            .channels
            .iter()
            .filter_map(|c| rest.remove(&c.instance)),
    );
    if !community.direct.is_empty() {
        items.push(heading("私聊"));
        items.extend(community.direct.iter().map(|d| Place {
            id: Some(d.room.id),
            instance: d.room.instance.clone(),
            name: d.room.name.clone(),
            avatar: d.room.avatar.clone(),
            icon_upload_id: None,
            mode: Mode::Direct,
            preview: d.preview.clone(),
        }));
    }
    items
}

#[test]
fn grouped_channels_never_absorb_unassigned_or_hidden_rooms() {
    use rble_core::chat::{Directory, Layout, Listing, Section};

    let listing = |id, name: &str| Listing {
        id,
        name: name.into(),
        instance: name.into(),
        nickname: String::new(),
        avatar: String::new(),
        icon_upload_id: None,
        mode: Mode::Mixed,
    };
    let channels = vec![listing(0, "默认"), listing(1, "语音"), listing(2, "大厅")];
    let mut community = Community {
        previews: channels
            .iter()
            .map(|ch| (ch.instance.clone(), Preview::default()))
            .collect(),
        directory: Directory {
            layout: Layout::default(),
            channels,
        },
        direct: Vec::new(),
    };
    let ungrouped = ordered(&community);
    assert_eq!(ungrouped[0].name, "频道");
    assert!(ungrouped[0].id.is_none() && ungrouped[1..].iter().all(|row| row.id.is_some()));
    community.directory.layout.sections = vec![
        Section {
            title: "隐藏".into(),
            channels: vec!["不可见".into()],
        },
        Section {
            title: "社区".into(),
            channels: vec!["大厅".into(), "语音".into()],
        },
    ];
    let list = ordered(&community);
    let names = list
        .iter()
        .map(|row| (row.name.as_str(), row.id))
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            ("社区", None),
            ("大厅", Some(2)),
            ("语音", Some(1)),
            ("其他频道", None),
            ("默认", Some(0))
        ]
    );
}

async fn load(session: &Session, active: Option<u32>) -> Result<Option<Community>> {
    match session.community().await {
        Ok(view) => Ok(Some(view)),
        // Before schema 10 a native admission was mandatory for *all* rooms.
        Err(Error::Api(404, _)) => {
            let Some(id) = active else { return Ok(None) };
            let directory = session.directory().await?;
            let previews = directory
                .channels
                .iter()
                .map(|c| {
                    (
                        c.instance.clone(),
                        Preview {
                            can_join: true,
                            can_browse: c.id == id,
                            ..Default::default()
                        },
                    )
                })
                .collect();
            Ok(Some(Community {
                directory,
                direct: vec![],
                previews,
            }))
        }
        Err(e) => Err(e),
    }
}

// Independent of Selection::current, read receipts and drafts. The caller
// uses the visible timeline directly while browsing the voice channel.
pub(super) async fn voice_preview(
    session: &Session,
    emit: &Emit,
    mut voice: watch::Receiver<Option<u32>>,
    mut preview: watch::Receiver<Option<Destination>>,
) -> Result<()> {
    let mut live = *voice.borrow_and_update();
    loop {
        tokio::select! {
            // The voice task also publishes unchanged IDs for roster events.
            changed = voice.wait_for(|v| *v != live) => live = *changed.map_err(|_| Error::Disconnected)?,
            r = preview.changed() => r.map_err(|_| Error::Disconnected)?,
        }
        if preview.borrow().as_ref().map(|d| d.channel) != live || live.is_none() {
            continue;
        }
        // Coalesce edits, then check the latest channel before requesting data.
        sleep(Duration::from_millis(90)).await;
        live = *voice.borrow_and_update();
        let Some(destination) = preview.borrow_and_update().clone() else {
            continue;
        };
        if Some(destination.channel) != live {
            continue;
        }
        let result = tokio::select! {
            changed = voice.wait_for(|v| *v != live) => {
                live = *changed.map_err(|_| Error::Disconnected)?;
                preview.mark_changed();
                continue;
            },
            result = session.channel(destination.clone(), None, None) => result,
        };
        let items = match result {
            Ok(page) => excerpts(&page),
            Err(Error::Revoked) => return Err(Error::Revoked),
            Err(_) => Vec::new(),
        };
        if *voice.borrow() == live && preview.borrow().as_ref() == Some(&destination) {
            emit(Update::VoicePreview { destination, items });
        }
    }
}

/// Only plain, bounded text crosses into the call panel. Never include
/// attachment URLs, private conversations, forum posts or withdrawn bodies.
pub fn excerpts(page: &rble_core::chat::Snapshot) -> Vec<(String, String)> {
    if page.channel.profile.mode != Mode::Mixed || page.topic.is_some() {
        return Vec::new();
    }
    let mut items = page
        .messages
        .iter()
        .rev()
        .filter_map(|m| {
            let body = m.content.as_ref()?;
            let text: String = body
                .runs
                .iter()
                .flat_map(|r| r.text.chars())
                .take(96)
                .collect();
            let line = if !text.trim().is_empty() {
                text.split_whitespace().collect::<Vec<_>>().join(" ")
            } else if let Some(media) = body.attachments.first() {
                if media.is_video() {
                    "[视频]"
                } else {
                    "[图片]"
                }
                .to_owned()
            } else {
                body.card.as_ref()?.title.chars().take(96).collect()
            };
            Some((m.nickname.clone(), line))
        })
        .take(3)
        .collect::<Vec<_>>();
    items.reverse();
    items
}

pub(super) async fn run(
    session: &Session,
    emit: &Emit,
    voice: &watch::Sender<Intent>,
    mut active: watch::Receiver<Option<u32>>,
    selected: &super::timeline::Selection,
    mut changes: watch::Receiver<Invalidation>,
    mut direct: mpsc::Receiver<(u32, i64)>,
) -> Result<()> {
    let mut navigation: Option<(u32, Destination)> = None;
    let mut failures = 0;
    let mut last: Option<Vec<Place>> = None;
    let mut sent_full = 0;
    loop {
        let flags = *changes.borrow_and_update();
        let live = *active.borrow_and_update();
        match load(session, live).await {
            Ok(Some(view)) => {
                failures = 0;
                let items = ordered(&view);
                selected.restrict(&items);
                voice.send_if_modified(|v| {
                    if v.directory.as_deref() == Some(&view.directory) {
                        return false;
                    }
                    v.directory = Some(Arc::new(view.directory));
                    true
                });
                if navigation.is_some() || flags.full != sent_full || last.as_ref() != Some(&items)
                {
                    sent_full = flags.full;
                    last = Some(items.clone());
                    emit(Update::Community { items })
                }
                if let Some((request, target)) = navigation.take() {
                    let destination = last
                        .as_ref()
                        .is_some_and(|v| {
                            v.iter().any(|p| {
                                p.instance == target.instance && p.id == Some(target.channel)
                            })
                        })
                        .then_some(target);
                    emit(Update::Direct {
                        request,
                        destination,
                    });
                }
            }
            Ok(None) => {
                selected.restrict(&[]);
                last = None;
                emit(Update::Community { items: vec![] })
            }
            Err(Error::Revoked) => return Err(Error::Revoked),
            Err(e) => {
                failures += 1;
                if failures == 2 {
                    emit(Update::failure(&e))
                }
            }
        }
        if let Some((request, _)) = navigation.take() {
            emit(Update::Direct {
                request,
                destination: None,
            })
        }
        // One directory snapshot for all visible occupants. No per-member
        // polling or high-frequency quality events on the voice connection.
        let has_voice = last
            .as_ref()
            .is_some_and(|places| places.iter().any(|p| !p.preview.members.is_empty()));
        let delay = if failures > 0 {
            Duration::from_millis(250 << failures.min(5))
        } else if flags.online {
            Duration::from_secs(12)
        } else {
            Duration::from_secs(5)
        };
        tokio::select! {
            Some((request,member))=direct.recv()=>{
                match session.direct(member).await{
                    Ok(d)=>navigation=Some((request,Destination{channel:d.room.id,instance:d.room.instance,topic:None})),
                    Err(Error::Revoked)=>return Err(Error::Revoked),
                    Err(e)=>{
                        emit(Update::Direct{request,destination:None});
                        emit(Update::failure(&e))
                    }
                }
            }
            result=changes.changed()=>if result.is_err(){return Ok(())},
            result=active.changed()=>if result.is_err(){return Ok(())},
            _=sleep(delay),if failures>0 || !flags.online || has_voice=>{}
        }
        // A single move, bulk permission edit, or message burst produces one request.
        sleep(Duration::from_millis(90)).await;
    }
}
