//! Bounded, session-scoped media work shared by Slint, SwiftUI and Compose.
//! No data URLs or untrusted external images enter the preview pipeline.
use super::{Emit, Update};
use rble_core::{
    Error, Identity, Result, Session,
    chat::Attachment,
    files::{Progress, Transfer},
    pictures::{
        Decoration, DecorationKey, ImportedCosmetic, Opened, Preview, PreviewStore, VideoInfo,
    },
    upload::Purpose,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
};
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MediaAction {
    Cache {
        clear: bool,
    },
    Preview {
        target: Preview,
    },
    Decoration {
        key: DecorationKey,
    },
    Open {
        upload_id: i64,
    },
    Close {
        upload_id: i64,
    },
    ChannelIcon {
        request: String,
        path: PathBuf,
        instance: String,
    },
    Cover {
        request: String,
        path: Option<PathBuf>,
    },
    Avatar {
        request: String,
        path: Option<PathBuf>,
    },
    #[serde(skip)]
    Crop {
        request: String,
        instance: Option<String>,
        draft: Box<super::AvatarDraft>,
    },
    Cosmetic {
        request: String,
        path: PathBuf,
    },
    Attach {
        request: String,
        channel: u32,
        instance: String,
        path: PathBuf,
        video: bool,
        info: Option<VideoInfo>,
    },
    // A local, already compressed paste cannot be forged through the JSON bridge.
    #[serde(skip)]
    Paste {
        request: String,
        channel: u32,
        instance: String,
        photo: Box<super::PastedPhoto>,
    },
    Cancel {
        request: String,
    },
}
#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MediaEvent {
    Cache {
        bytes: Option<u64>,
    },
    Ready {
        enabled: bool,
        remaining: Option<u64>,
    },
    Preview {
        target: Preview,
        path: Option<PathBuf>,
    },
    Decoration {
        key: DecorationKey,
        artwork: Option<Box<Decoration>>,
    },
    Loading {
        upload_id: i64,
        state: Progress,
    },
    Open {
        upload_id: i64,
        path: Option<PathBuf>,
        video: bool,
        #[serde(skip)]
        cached: bool,
    },
    Done {
        request: String,
        success: bool,
        attachment: Option<Attachment>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cosmetic: Option<Box<ImportedCosmetic>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        icon_upload_id: Option<i64>,
    },
}
fn send(emit: &Emit, event: MediaEvent) {
    emit(Update::Media { event })
}
fn done(emit: &Emit, request: String, result: Option<Output>) {
    let success = result.is_some();
    let mut attachment = None;
    let mut cosmetic = None;
    let mut icon_upload_id = None;
    match result {
        Some(Output::ChannelIcon(id)) => icon_upload_id = Some(id),
        Some(Output::Attachment(value)) => attachment = Some(value),
        Some(Output::Profile(user)) => emit(Update::Account { user }),
        Some(Output::Cosmetic(value)) => cosmetic = Some(value),
        None => {}
    }
    send(
        emit,
        MediaEvent::Done {
            request,
            success,
            attachment,
            cosmetic,
            icon_upload_id,
        },
    );
}
pub(super) fn refused(action: MediaAction, emit: &Emit) {
    match action {
        MediaAction::Cache { .. } => send(emit, MediaEvent::Cache { bytes: None }),
        MediaAction::Preview { target } => send(emit, MediaEvent::Preview { target, path: None }),
        MediaAction::Decoration { key } => send(emit, Read::Art(key).missing()),
        MediaAction::Cancel { .. } | MediaAction::Close { .. } => (),
        MediaAction::Open { upload_id } => send(
            emit,
            MediaEvent::Open {
                upload_id,
                path: None,
                video: false,
                cached: false,
            },
        ),
        MediaAction::Attach { request, .. }
        | MediaAction::Paste { request, .. }
        | MediaAction::ChannelIcon { request, .. }
        | MediaAction::Cover { request, .. }
        | MediaAction::Avatar { request, .. }
        | MediaAction::Crop { request, .. }
        | MediaAction::Cosmetic { request, .. } => {
            done(emit, request, None);
            emit(Update::Failure {
                message: "正在处理其他文件，请稍后重试。",
            });
        }
    }
}
// Stills, attachment thumbnails and decorations share three workers. A
// gallery of badges cannot create a second unbounded pool of CDN requests.
#[derive(Clone, Copy, Eq, PartialEq, Hash)]
enum Read {
    Picture(Preview),
    Art(DecorationKey),
}
impl Read {
    fn page_only(&self) -> bool {
        matches!(self, Self::Picture(Preview::Image(_) | Preview::Video(_)))
    }
    fn missing(self) -> MediaEvent {
        match self {
            Self::Picture(target) => MediaEvent::Preview { target, path: None },
            Self::Art(key) => MediaEvent::Decoration { key, artwork: None },
        }
    }
    async fn fetch(self, store: &PreviewStore, session: &Session) -> MediaEvent {
        match self {
            Self::Picture(target) => MediaEvent::Preview {
                target,
                path: store.preview(session, target).await.ok(),
            },
            Self::Art(key) => MediaEvent::Decoration {
                key,
                artwork: store.decoration(session, key).await.ok().map(Box::new),
            },
        }
    }
}
enum Output {
    Profile(Box<Identity>),
    Cosmetic(Box<ImportedCosmetic>),
    ChannelIcon(i64),
    Attachment(Attachment),
}
async fn transfer(session: &Session, action: MediaAction) -> Result<Output> {
    match action {
        MediaAction::Crop {
            instance, draft, ..
        } => {
            let media = session.upload_cropped_avatar(*draft, instance).await?;
            if media.purpose == Purpose::ChannelIcon {
                Ok(Output::ChannelIcon(media.id))
            } else {
                Ok(Output::Profile(Box::new(
                    session.select_avatar(Some(media.id)).await?,
                )))
            }
        }
        MediaAction::Cosmetic { path, .. } => Ok(Output::Cosmetic(Box::new(
            session.upload_cosmetic(path).await?,
        ))),
        MediaAction::ChannelIcon { path, instance, .. } => Ok(Output::ChannelIcon(
            session.upload_channel_icon(path, instance).await?.id,
        )),
        MediaAction::Cover { path, .. } => {
            let upload = match path {
                Some(path) => Some(session.upload_cover(path).await?.id),
                None => None,
            };
            Ok(Output::Profile(Box::new(
                session.select_cover(upload).await?,
            )))
        }
        MediaAction::Avatar { path, .. } => {
            let upload = match path {
                Some(path) => Some(session.upload_picture(path, None).await?.id),
                None => None,
            };
            Ok(Output::Profile(Box::new(
                session.select_avatar(upload).await?,
            )))
        }
        MediaAction::Paste {
            photo, instance, ..
        } => {
            let item = session.upload_paste(*photo, instance).await?;
            if item.purpose != Purpose::Image {
                return Err(Error::Protocol);
            }
            Ok(Output::Attachment(Attachment::Image { upload_id: item.id }))
        }
        MediaAction::Attach {
            path,
            instance,
            video,
            info,
            ..
        } => {
            let item = if video {
                session.upload_clip(path, instance, info).await?
            } else {
                session.upload_picture(path, Some(instance)).await?
            };
            let upload_id = item.id;
            Ok(Output::Attachment(match item.purpose {
                Purpose::Image => Attachment::Image { upload_id },
                Purpose::Video => Attachment::Video { upload_id },
                _ => return Err(Error::Protocol),
            }))
        }
        _ => Err(Error::Protocol),
    }
}

type Pending = Option<(String, Option<rble_core::chat::Destination>)>;
async fn availability(session: &Session, directory: &Path, emit: &Emit) -> Option<PreviewStore> {
    // Older installations without the optional service remain usable.
    let usage = session.media_usage().await.ok()?;
    let store = usage
        .public_base_url
        .as_deref()
        .filter(|_| usage.enabled)
        .and_then(|base| PreviewStore::new(directory, session, base).ok());
    send(
        emit,
        MediaEvent::Ready {
            enabled: store.is_some(),
            remaining: (usage.quota_bytes > 0).then(|| {
                usage
                    .quota_bytes
                    .saturating_sub(usage.used_bytes.saturating_add(usage.reserved_bytes))
            }),
        },
    );
    store
}

pub(super) async fn run(
    session: &Session,
    directory: &Path,
    mut rx: mpsc::Receiver<MediaAction>,
    mut selected: watch::Receiver<Option<rble_core::chat::Destination>>,
    emit: &Emit,
) -> Result<()> {
    let Some(store) = availability(session, directory, emit).await else {
        while let Some(action) = rx.recv().await {
            refused(action, emit)
        }
        return Ok(());
    };
    let session = session.clone().with_upload_cache(directory);
    let mut work: JoinSet<Result<Output>> = JoinSet::new();
    let mut pending: Pending = None;
    let mut previews = JoinSet::new();
    let mut ornaments = JoinSet::new();
    let mut opening: JoinSet<Result<Opened>> = JoinSet::new();
    let mut opened = None;
    let mut viewing = None;
    let mut requested = HashSet::<Read>::new();
    let mut waiting = VecDeque::<Read>::new();
    let mut channel = selected.borrow_and_update().clone();
    loop {
        // Leave control commands (in particular cancellation) responsive even
        // if all three network slots are waiting on a slow CDN.
        while previews.len() + ornaments.len() < 3 {
            let Some(target) = waiting.pop_front() else {
                break;
            };
            let (store, session) = (store.clone(), session.clone());
            let jobs = if target.page_only() {
                &mut previews
            } else {
                &mut ornaments
            };
            jobs.spawn(async move { (target, target.fetch(&store, &session).await) });
        }
        tokio::select! {
            changed=selected.changed()=>{
                if changed.is_err() {return Ok(())}
                let active=selected.borrow_and_update().clone();
                if active==channel {continue}
                channel=active.clone();
                // The voice roster and profile stay visible across text
                // channels. Only the attachment reads belong to this page.
                waiting.retain(|r| !r.page_only());
                if pending.as_ref().is_some_and(|(_,room)|room.is_some() && *room!=active) {
                    work=JoinSet::new();
                    if let Some((request,_))=pending.take(){done(emit,request,None)}
                }
                opening=JoinSet::new();
                drop(opened.take());
                if let Some(upload_id)=viewing.take() {
                    send(emit,MediaEvent::Open{upload_id,path:None,video:false,cached:false});
                }
                previews=JoinSet::new();
                requested.retain(|target| {
                    if target.page_only() {
                        send(emit,target.missing());
                        return false;
                    }
                    true
                });
            }
            Some(result)=work.join_next(), if !work.is_empty()=>{
                let Some((request,_))=pending.take() else {continue};
                match result.unwrap_or(Err(Error::Cache)){
                    Ok(value)=>done(emit,request,Some(value)),
                    Err(Error::Revoked)=>return Err(Error::Revoked),
                    Err(e)=>{done(emit,request,None);emit(Update::failure(&e));}
                }
            }
            Some(result)=previews.join_next(), if !previews.is_empty()=>{
                if let Ok((target,event))=result{
                    requested.remove(&target);
                    send(emit,event);
                }
            }
            Some(result)=ornaments.join_next(), if !ornaments.is_empty()=>{
                if let Ok((target,event))=result{
                    requested.remove(&target);
                    send(emit,event);
                }
            }
            Some(result)=opening.join_next(), if !opening.is_empty()=>{
                let Some(upload_id)=viewing else {continue};
                match result.unwrap_or(Err(Error::Cache)) {
                    Ok(file)=>{
                        send(emit,MediaEvent::Open{upload_id,path:Some(file.path.clone()),video:file.video,cached:file.cached});
                        opened=Some(file);
                    }
                    Err(Error::Revoked)=>return Err(Error::Revoked),
                    Err(_)=>{
                        viewing=None;
                        send(emit,MediaEvent::Open{upload_id,path:None,video:false,cached:false});
                        emit(Update::Failure{message:"附件已撤下、格式无效或当前无法访问。"})
                    }
                }
            }
            action=rx.recv()=>{
                let Some(action)=action else{return Ok(())};
                match action {
                    MediaAction::Cache{..}=>unreachable!("handled by the session"),
                    op @ (MediaAction::Preview{..} | MediaAction::Decoration{..})=>{
                        let target = match op {
                            MediaAction::Preview{target} => Read::Picture(target),
                            MediaAction::Decoration{key} => Read::Art(key),
                            _=>unreachable!(),
                        };
                        if requested.insert(target) {
                            if waiting.len()>=48 && let Some(old)=waiting.pop_front() {
                                requested.remove(&old);
                                send(emit,old.missing());
                            }
                            waiting.push_back(target);
                        }
                    }
                    MediaAction::Open{upload_id}=>{
                        opening=JoinSet::new();
                        drop(opened.take());
                        viewing=Some(upload_id);
                        let (store,session,emit)=(store.clone(),session.clone(),emit.clone());
                        opening.spawn(async move {
                            let progress=Transfer::new(move|state|send(&emit,MediaEvent::Loading{upload_id,state}));
                            store.open(&session,upload_id,&progress).await
                        });
                    }
                    MediaAction::Close{upload_id}=>{
                        if viewing==Some(upload_id) {
                            viewing=None;
                            opening=JoinSet::new();
                            drop(opened.take());
                        }
                    }
                    MediaAction::Cancel{request}=>{
                        if pending.as_ref().is_some_and(|(nonce,_)| *nonce==request) {
                            work=JoinSet::new();
                            pending=None;
                            done(emit,request,None);
                        }
                    }
                    op=>{
                        let (request,room)=match &op {
                            MediaAction::Attach{request,channel,instance,..} |
                            MediaAction::Paste{request,channel,instance,..}=>{
                                let active=selected.borrow().clone();
                                if !active.as_ref().is_some_and(|d|d.channel==*channel && d.instance==*instance) {
                                    refused(op,emit);continue;
                                }
                                (request,active)
                            },
                            MediaAction::ChannelIcon{request,..}|MediaAction::Avatar{request,..}|MediaAction::Crop{request,..}|MediaAction::Cover{request,..}|MediaAction::Cosmetic{request,..}=>(request,None),
                            _=>unreachable!(),
                        };
                        if pending.is_some() || request.is_empty() || request.len()>64 ||
                            (room.is_some() && room!=*selected.borrow()) {
                            refused(op,emit);
                            continue;
                        }
                        pending=Some((request.clone(),room));
                        let session=session.clone();
                        work.spawn(async move{transfer(&session,op).await});
                    }
                }
            }
        }
    }
}
