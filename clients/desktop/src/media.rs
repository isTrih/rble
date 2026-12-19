//! Bounded, session-scoped media work shared by Slint, SwiftUI and Compose.
//! No data URLs or untrusted external images enter the preview pipeline.
use super::{Emit, Update};
use rble_core::{
    Error, Identity, Result, Session,
    chat::Attachment,
    pictures::{Preview, PreviewStore, VideoInfo},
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
    Preview {
        target: Preview,
    },
    Open {
        upload_id: i64,
    },
    Avatar {
        request: String,
        path: Option<PathBuf>,
    },
    Attach {
        request: String,
        channel: u32,
        instance: String,
        path: PathBuf,
        video: bool,
        info: Option<VideoInfo>,
    },
    Cancel {
        request: String,
    },
}
#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MediaEvent {
    Ready {
        enabled: bool,
        can_avatar: bool,
        remaining: u64,
    },
    Preview {
        target: Preview,
        path: Option<PathBuf>,
    },
    Open {
        upload_id: i64,
        url: String,
    },
    Done {
        request: String,
        success: bool,
        attachment: Option<Attachment>,
    },
}
fn send(emit: &Emit, event: MediaEvent) {
    emit(Update::Media { event })
}
fn done(emit: &Emit, request: String, success: bool, attachment: Option<Attachment>) {
    send(
        emit,
        MediaEvent::Done {
            request,
            success,
            attachment,
        },
    );
}
pub(super) fn refused(action: MediaAction, emit: &Emit) {
    match action {
        MediaAction::Preview { target } => send(emit, MediaEvent::Preview { target, path: None }),
        MediaAction::Cancel { .. } => (),
        other => {
            if let MediaAction::Attach { request, .. } | MediaAction::Avatar { request, .. } = other
            {
                done(emit, request, false, None);
            }
            emit(Update::Failure {
                message: "正在处理其他文件，请稍后重试。",
            });
        }
    }
}
enum Output {
    Profile(Box<Identity>),
    Attachment(Attachment),
}
async fn transfer(session: &Session, action: MediaAction) -> Result<Output> {
    match action {
        MediaAction::Avatar { path, .. } => {
            let upload = match path {
                Some(path) => Some(session.upload_picture(path, None).await?.id),
                None => None,
            };
            Ok(Output::Profile(Box::new(
                session.select_avatar(upload).await?,
            )))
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

type Pending = Option<(String, Option<u32>)>;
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
            can_avatar: store.is_some()
                && session
                    .user
                    .permissions
                    .parse::<u64>()
                    .is_ok_and(|p| p & (1 << 11) != 0),
            remaining: usage
                .quota_bytes
                .saturating_sub(usage.used_bytes.saturating_add(usage.reserved_bytes)),
        },
    );
    store
}

pub(super) async fn run(
    session: &Session,
    directory: &Path,
    mut rx: mpsc::Receiver<MediaAction>,
    mut voice: watch::Receiver<Option<u32>>,
    emit: &Emit,
) -> Result<()> {
    let Some(store) = availability(session, directory, emit).await else {
        while let Some(action) = rx.recv().await {
            refused(action, emit)
        }
        return Ok(());
    };
    let mut work: JoinSet<Result<Output>> = JoinSet::new();
    let mut pending: Pending = None;
    let mut previews = JoinSet::new();
    let mut opening = JoinSet::new();
    let mut requested = HashSet::new();
    let mut waiting = VecDeque::new();
    let mut channel = *voice.borrow_and_update();
    loop {
        // Leave control commands (in particular cancellation) responsive even
        // if all three network slots are waiting on a slow CDN.
        while previews.len() < 3 {
            let Some(target) = waiting.pop_front() else {
                break;
            };
            let (store, session) = (store.clone(), session.clone());
            previews.spawn(async move { (target, store.preview(&session, target).await.ok()) });
        }
        tokio::select! {
            changed=voice.changed()=>{
                if changed.is_err() {return Ok(())}
                let active=*voice.borrow_and_update();
                if active==channel {continue}
                channel=active;
                waiting.clear();
                if pending.as_ref().is_some_and(|(_,room)|room.is_some() && *room!=active) {
                    work=JoinSet::new();
                    if let Some((request,_))=pending.take(){done(emit,request,false,None)}
                }
                opening=JoinSet::new();
                previews=JoinSet::new();
                for target in requested.drain(){send(emit,MediaEvent::Preview{target,path:None});}
            }
            Some(result)=work.join_next(), if !work.is_empty()=>{
                let Some((request,_))=pending.take() else {continue};
                match result.unwrap_or(Err(Error::Cache)){
                    Ok(Output::Profile(user))=>{
                        emit(Update::Account {user});
                        done(emit,request,true,None);
                    }
                    Ok(Output::Attachment(item))=>done(emit,request,true,Some(item)),
                    Err(Error::Revoked)=>return Err(Error::Revoked),
                    Err(e)=>{done(emit,request,false,None);emit(Update::failure(&e));}
                }
            }
            Some(result)=previews.join_next(), if !previews.is_empty()=>{
                if let Ok((target,path))=result{
                    requested.remove(&target);
                    send(emit,MediaEvent::Preview{target,path});
                }
            }
            Some(result)=opening.join_next(), if !opening.is_empty()=>{
                if let Ok(Ok(event))=result {send(emit,event)}
                else{emit(Update::Failure{message:"附件已撤下或当前无法访问。"})}
            }
            action=rx.recv()=>{
                let Some(action)=action else{return Ok(())};
                match action {
                    MediaAction::Preview{target}=>{
                        if requested.insert(target) {
                            if waiting.len()>=48 && let Some(old)=waiting.pop_front() {
                                requested.remove(&old);
                                send(emit,MediaEvent::Preview{target:old,path:None});
                            }
                            waiting.push_back(target);
                        }
                    }
                    MediaAction::Open{upload_id}=>{
                        if !opening.is_empty(){continue}
                        let (store,session)=(store.clone(),session.clone());
                        opening.spawn(async move {
                            let url=store.open_url(&session,upload_id).await?;
                            Ok::<_,Error>(MediaEvent::Open{upload_id,url:url.into()})
                        });
                    }
                    MediaAction::Cancel{request}=>{
                        if pending.as_ref().is_some_and(|(nonce,_)| *nonce==request) {
                            work=JoinSet::new();
                            pending=None;
                            done(emit,request,false,None);
                        }
                    }
                    op=>{
                        let (request,room)=match &op {
                            MediaAction::Attach{request,channel,..}=>(request,Some(*channel)),
                            MediaAction::Avatar{request,..}=>(request,None),
                            _=>unreachable!(),
                        };
                        if pending.is_some() || request.is_empty() || request.len()>64 ||
                            (room.is_some() && room!=*voice.borrow()) {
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
