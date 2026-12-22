//! Session state is owned by one background runtime. Dropping an authenticated
//! scope cancels the event stream, all pending requests and both voice sockets.
use super::{
    Command, Configuration, Emit, Update, media,
    room::{self, Intent},
    security, timeline,
};
use rble_core::{
    Device, Error, Renewal, Result, ServerAddress, Session, audio,
    cache::Cache,
    chat::{ChannelJob, JobState},
};
use std::{
    fs,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{mpsc, watch},
    time::{sleep, timeout},
};
use zeroize::Zeroizing;

pub(super) struct Workers<'a> {
    pub voice: &'a tokio::runtime::Handle,
    pub trace: super::diagnostics::Trace,
    pub media_root: Option<std::path::PathBuf>,
    pub build: u32,
}
pub(super) async fn run(
    config: Configuration,
    mut rx: mpsc::Receiver<Command>,
    voice: watch::Sender<Intent>,
    emit: &Emit,
    checks: &super::checks::Checks,
    workers: Workers<'_>,
) -> Result<()> {
    fs::create_dir_all(&config.directory).map_err(|_| Error::Cache)?;
    let mut cache = Cache::open(&config.directory.join("client.sqlite"))?;
    let local = config.loopback_ca.is_some();
    let (recent, auto_resume) = if local {
        (ServerAddress::new(super::TEST_HOST)?, false)
    } else {
        cache.recent()?.unwrap_or_default()
    };
    checks.available(!auto_resume);
    emit(Update::Ready {
        host: recent.host().into(),
        resumable: auto_resume,
    });
    let mut startup = auto_resume.then(|| Command::Resume {
        host: recent.host().into(),
    });
    loop {
        let command = if let Some(restore) = startup.take() {
            restore
        } else if let Some(c) = rx.recv().await {
            c
        } else {
            return Ok(());
        };
        checks.available(false);
        emit(Update::Busy { active: true });
        let result = authenticate(command, &config, &mut cache, workers.build, emit).await;
        if !matches!(result, Ok(Some(_))) {
            checks.available(true);
        }
        emit(Update::Busy { active: false });
        let mut login = match result {
            Ok(Some(account)) => account,
            Ok(None) => continue,
            Err(e) => {
                emit(Update::failure(&e));
                continue;
            }
        };
        if let Some(root) = &workers.media_root {
            login.session.move_media_cache(&config.directory, root);
        }
        let result = signed_in(
            &mut login,
            &cache,
            workers.media_root.as_deref().unwrap_or(&config.directory),
            &mut rx,
            &voice,
            emit,
            &workers,
        )
        .await;
        voice.send_replace(Intent::default());
        if rx.is_closed() && matches!(result, Err(Error::Disconnected)) {
            // Closing the app keeps a remembered session. An explicit Logout
            // queued before close still clears the vault and revokes the server.
            return Ok(());
        }
        let Login {
            session,
            proof,
            saved,
            ..
        } = login;
        let host = session.server();
        // Sleep or suspension may have outlived the access token. Only the
        // installation-bound proof can restore the expired connection.
        if saved
            && matches!(result, Err(Error::Revoked))
            && proof.is_some_and(|p| p.expires_at <= now() && p.until > now())
        {
            emit(Update::SignedOut);
            emit(Update::Ready {
                host: host.host().into(),
                resumable: true,
            });
            startup = Some(Command::Resume {
                host: host.host().into(),
            });
            continue;
        }
        let mut cleared = cache.remember(host, false).is_ok();
        if saved {
            cleared &= security::store(host, None).is_ok();
        }
        checks.available(true);
        emit(Update::SignedOut);
        emit(Update::Ready {
            host: host.host().into(),
            resumable: false,
        });
        if !cleared {
            emit(Update::failure(&Error::Cache));
        }
        match result {
            Ok(()) => {
                if !matches!(
                    timeout(Duration::from_secs(4), session.logout()).await,
                    Ok(Ok(()) | Err(Error::Revoked))
                ) {
                    emit(Update::Failure {
                        message: "已退出本机，未能确认服务器已撤销。可在其他设备的登录设备列表移除本次会话。",
                    });
                }
            }
            Err(e) => emit(Update::failure(&e)),
        }
    }
}

struct Login {
    session: Session,
    device: Device,
    proof: Option<Renewal>,
    saved: bool,
    restored: bool,
}
pub(super) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

async fn authenticate(
    command: Command,
    config: &Configuration,
    cache: &mut Cache,
    build: u32,
    emit: &Emit,
) -> Result<Option<Login>> {
    let installed = |host: &ServerAddress| -> Result<Device> {
        let mut device = cache.device(host)?;
        if build > 0 {
            device.app_version.push_str(&format!("+{build}"));
        }
        Ok(device)
    };
    let restored = matches!(command, Command::Resume { .. });
    let (session, device, proof) = match command {
        Command::Login {
            host,
            username,
            password,
            invite,
            remember,
        } => {
            let password = Zeroizing::new(password);
            let invite = invite.map(Zeroizing::new);
            let client = config.client(&host)?;
            let device = installed(client.server())?;
            let (session, proof) = client
                .sign_in(
                    username.trim(),
                    &password,
                    invite.as_ref().map(|v| v.trim()),
                    &device,
                    remember && config.loopback_ca.is_none(),
                )
                .await?;
            (session, device, proof)
        }
        Command::Resume { host } => {
            let client = config.client(&host)?;
            if config.loopback_ca.is_some()
                || cache.recent()?.as_ref() != Some(&(client.server().clone(), true))
            {
                return Err(Error::Cache);
            }
            let device = installed(client.server())?;
            let result = match security::read(client.server()) {
                Ok(t) => client.resume(t, &device).await,
                Err(e) => Err(e),
            };
            if matches!(result, Err(Error::Revoked)) {
                cache.remember(client.server(), false)?;
                let _ = security::store(client.server(), None);
                emit(Update::Ready {
                    host,
                    resumable: false,
                });
            }
            let (session, proof) = result?;
            (session, device, Some(proof))
        }
        Command::Reset {
            host,
            code,
            password,
        } => {
            let code = Zeroizing::new(code);
            let password = Zeroizing::new(password);
            config.client(&host)?.reset(code.trim(), &password).await?;
            emit(Update::PasswordReset {
                message: "已重置密码，请使用新密码登录。",
            });
            return Ok(None);
        }
        _ => return Ok(None),
    };
    let server = session.server();
    let mut saved = false;
    if let Some(proof) = &proof {
        saved = security::store(server, Some(proof.credential())).is_ok();
        if !saved {
            emit(Update::Failure {
                message: "系统凭据存储不可用，本次仅临时登录。",
            })
        }
    } else if config.loopback_ca.is_none()
        && cache.recent()?.as_ref() == Some(&(server.clone(), true))
        && security::store(server, None).is_err()
    {
        emit(Update::failure(&Error::Cache));
    }
    if cache.remember(server, saved).is_err() {
        emit(Update::failure(&Error::Cache));
    }
    Ok(Some(Login {
        session,
        device,
        proof,
        saved,
        restored,
    }))
}

async fn maintain(
    session: &Session,
    device: &Device,
    proof: &mut Option<Renewal>,
    saved: &mut bool,
    emit: &Emit,
) -> Result<()> {
    let Some(proof) = proof else {
        return std::future::pending().await;
    };
    loop {
        let remaining = proof.expires_at - now();
        if remaining <= 0 {
            return Err(Error::Revoked);
        }
        if remaining > 300 || proof.expires_at >= proof.until {
            let seconds = if proof.expires_at >= proof.until {
                remaining
            } else {
                remaining - 300
            };
            sleep(Duration::from_secs(seconds.min(300) as u64)).await;
            continue;
        }
        match session.renew(proof, device).await {
            Ok(rotated) => {
                *proof = rotated;
                if *saved && security::store(session.server(), Some(proof.credential())).is_err() {
                    *saved = false;
                    let _ = security::store(session.server(), None);
                    emit(Update::Failure {
                        message: "系统未能保存续期凭据，下次启动需重新登录。",
                    });
                }
            }
            Err(Error::Revoked) => return Err(Error::Revoked),
            Err(_) => sleep(Duration::from_secs(15)).await,
        }
    }
}

async fn signed_in(
    login: &mut Login,
    cache: &Cache,
    directory: &std::path::Path,
    rx: &mut mpsc::Receiver<Command>,
    voice: &watch::Sender<Intent>,
    emit: &Emit,
    workers: &Workers<'_>,
) -> Result<()> {
    let session = &login.session;
    let host = session.server();
    let listener = session.user.id;
    let intent = Intent {
        levels: Arc::new(cache.levels(host, listener)?),
        audio: cache.audio(host, listener)?,
        ..Default::default()
    };
    let mut last_saved = intent.audio.clone();
    voice.send_replace(intent);
    let mut preferences = voice.subscribe();
    emit(Update::Account {
        user: Box::new(session.user.clone()),
    });
    emit(Update::Preferences {
        options: last_saved.clone(),
        resumable: login.saved,
        restored: login.restored,
        member_lists: cache.member_lists(host, listener).unwrap_or_default(),
    });
    let (tx, requests) = mpsc::channel(16);
    let (active, in_voice) = watch::channel(None);
    let selected = timeline::Selection::new();
    let (published, cards) = watch::channel(Default::default());
    let (theme, appearance) = watch::channel(());
    let (notify, notifications) = watch::channel(timeline::Invalidation::default());
    let (chat, commands) = mpsc::channel(16);
    let (files, media_actions) = mpsc::channel(64);
    let (library, file_actions) = mpsc::channel(8);
    let (open_direct, direct) = mpsc::channel(1);
    let (query, search) = watch::channel(None);
    let (tables, mut requests_for_tables) = mpsc::channel::<String>(32);
    // Native voice observes the latest controls directly. SQLite writes can
    // coalesce while locked, and key-down transitions are never persisted.
    let mut driver = tokio::task::JoinSet::new();
    let (identity, updates, controls) = (session.clone(), emit.clone(), voice.clone());
    let trace = workers.trace.clone();
    driver.spawn_on(
        async move { room::run(&identity, controls, active, published, &updates, &trace).await },
        workers.voice,
    );
    let actions = async {
        // A slow audio driver may stall device enumeration. Coalesce duplicate
        // requests, and never hold the account/management request queue behind it.
        let mut scan = tokio::task::JoinSet::new();
        let mut media_cache = tokio::task::JoinSet::new();
        loop {
            let command = tokio::select! {
                Some(result) = media_cache.join_next(), if !media_cache.is_empty() => {
                    emit(Update::Media { event: media::MediaEvent::Cache {
                        bytes: result.ok().flatten()
                    }});
                    continue;
                }
                result = scan.join_next(), if !scan.is_empty() => {
                    if let Some(Ok(items)) = result { emit(Update::AudioDevices { items }); }
                    else { emit(Update::failure(&Error::AudioDevice)); }
                    continue;
                },
                changed = preferences.changed() => {
                    changed.map_err(|_| Error::Disconnected)?;
                    let mut options = preferences.borrow_and_update().audio.clone();
                    options.pressed = false;
                    if options != last_saved {
                        if let Err(e) = cache.set_audio(host, listener, &options) {
                            emit(Update::failure(&e));
                        }
                        last_saved = options;
                    }
                    continue;
                },
                cmd = rx.recv() => cmd.ok_or(Error::Disconnected)?,
            };
            match command {
                Command::Logout => return Ok(()),
                Command::Files { request, action } => {
                    if let Err(e) = library.try_send((request, *action)) {
                        super::files::refused(request, &e.into_inner().1, emit)
                    }
                }
                Command::Media { action } => match *action {
                    // The local cache remains manageable even when the
                    // community disables uploads or storage is unreachable.
                    media::MediaAction::Cache { clear } => {
                        if media_cache.is_empty() {
                            let (user, root) = (session.clone(), directory.to_owned());
                            media_cache
                                .spawn_blocking(move || user.media_cache_bytes(&root, clear).ok());
                        }
                    }
                    action => {
                        if let Err(e) = files.try_send(action) {
                            media::refused(e.into_inner(), emit);
                        }
                    }
                },
                Command::TablePreview { code } => {
                    if rble_core::links::table_code(&code) {
                        let _ = tables.try_send(code);
                    }
                }
                Command::ListAudio => {
                    if scan.is_empty() {
                        scan.spawn_blocking(audio::devices);
                    }
                }
                Command::MemberList { channel, expanded } => {
                    if let Err(e) =
                        cache.set_member_list(host, listener, channel.as_deref(), expanded)
                    {
                        emit(Update::failure(&e));
                    }
                }
                Command::Level { member, percent } => {
                    match cache.set_level(host, listener, member, percent) {
                        Ok(()) => voice.send_modify(|v| {
                            let levels = Arc::make_mut(&mut v.levels);
                            if percent == 100 {
                                levels.remove(&member);
                            } else {
                                levels.insert(member, percent);
                            }
                        }),
                        Err(e) => emit(Update::failure(&e)),
                    }
                }
                Command::Browse { destination } => {
                    if destination.as_ref().is_none_or(|d| d.valid()) {
                        selected.current.send_if_modified(|which| {
                            if *which == destination {
                                return false;
                            }
                            *which = destination;
                            true
                        });
                    }
                }
                Command::VoicePreview { destination } => {
                    selected
                        .preview
                        .send_replace(destination.filter(|d| d.topic.is_none() && d.valid()));
                }
                Command::Direct { request, member } => {
                    if open_direct.try_send((request, member)).is_err() {
                        emit(Update::Direct {
                            request,
                            destination: None,
                        });
                        emit(Update::Failure {
                            message: "请等待当前私聊打开。",
                        });
                    }
                }
                Command::Targets {
                    request,
                    instance,
                    query: text,
                } => {
                    query.send_replace(Some((request, instance, text)));
                }
                Command::RefreshCommunity => {
                    notify.send_modify(|v| v.full = v.full.wrapping_add(1))
                }
                Command::Chat { request } => {
                    if let Err(e) = chat.try_send(request) {
                        e.into_inner().action.acknowledge(false, emit);
                        emit(Update::Failure {
                            message: "消息发送队列已满，请稍后重试。",
                        });
                    }
                }
                other => {
                    if let Err(err) = tx.try_send(other) {
                        match err.into_inner() {
                            Command::MemberCard { request, .. } => emit(Update::MemberCard {
                                request,
                                card: None,
                            }),
                            Command::Profile { request, .. } => emit(Update::ProfileResult {
                                request,
                                success: false,
                            }),
                            Command::Manage { request, .. } => emit(Update::Management {
                                request,
                                data: None,
                            }),
                            Command::Forward { request, .. } => emit(Update::Forward {
                                request,
                                success: false,
                            }),
                            _ => (),
                        }
                        emit(Update::Failure {
                            message: "仍在处理上一个请求，请稍后再试。",
                        });
                    }
                }
            }
        }
    };
    let result = tokio::select! {
        result=actions=>result,
        result=driver.join_next()=>result.and_then(|r|r.ok()).unwrap_or(Err(Error::Disconnected)),
        result=stream(session,emit,&tx,&notify,voice,&selected,&theme)=>result,
        result=super::appearance::follow(session,&login.device,cache,directory,emit,appearance)=>result,
        result=super::community::run(session,emit,voice,in_voice.clone(),&selected,notifications.clone(),direct)=>result,
        result=super::community::voice_preview(session,emit,in_voice,selected.preview.subscribe())=>result,
        result=super::community::search(session,emit,search)=>result,
        // Drop pending lookups and the lobby cache when this account disconnects.
        // Preview failures stay on the card, outside voice and IM requests.
        result=async {
            let mut lobby = rble_core::tables::Lobby::default();
            while let Some(code) = requests_for_tables.recv().await {
                if let Some(table) = lobby.preview(&code).await {
                    emit(Update::TablePreview { table });
                }
            }
            Ok(())
        }=>result,
        result=requests_loop(requests,session,emit,voice)=>result,
        result=super::files::run(session,file_actions,emit)=>result,
        result=media::run(session,directory,media_actions,selected.current.subscribe(),emit)=>result,
        result=timeline::run(session,&selected,notifications,commands,cards,emit)=>result,
        result=maintain(session,&login.device,&mut login.proof,&mut login.saved,emit)=>result,
    };
    driver.shutdown().await;
    result
}
async fn admin_directory(session: &Session, emit: &Emit) -> Result<()> {
    emit(Update::AdminDirectory {
        directory: Box::new(session.admin_directory().await?),
    });
    Ok(())
}
async fn channel_job(session: &Session, mut job: ChannelJob, emit: &Emit) -> Result<()> {
    for _ in 0..32 {
        match job.state {
            JobState::Applied => {
                admin_directory(session, emit).await?;
                emit(Update::AdminFeedback {
                    success: true,
                    message: "频道变更已生效。",
                });
                return Ok(());
            }
            JobState::Expired | JobState::Rejected => {
                emit(Update::AdminFeedback {
                    success: false,
                    message: "语音服务器未应用变更，请检查是否有人在线、受 ACL 保护或已设为默认。",
                });
                return Ok(());
            }
            JobState::Pending => {
                sleep(Duration::from_millis(300)).await;
                job = session.channel_job(job.id).await?;
            }
        }
    }
    Err(Error::Timeout)
}
async fn stream(
    session: &Session,
    emit: &Emit,
    tx: &mpsc::Sender<Command>,
    changes: &watch::Sender<timeline::Invalidation>,
    voice: &watch::Sender<Intent>,
    selected: &timeline::Selection,
    theme: &watch::Sender<()>,
) -> Result<()> {
    let mut cursor = None;
    let mut delay = 1;
    let mut online = None;
    loop {
        match session.events(cursor).await {
            Ok(mut stream) => loop {
                let event = match stream.next_event().await {
                    Ok(e) => e,
                    Err(Error::Revoked) => return Err(Error::Revoked),
                    Err(_) => break,
                };
                if online != Some(true) {
                    if online == Some(false) {
                        theme.send_replace(());
                        let _ = tx.try_send(Command::Refresh);
                    }
                    changes.send_modify(|v| {
                        v.online = true;
                        v.full = v.full.wrapping_add(1);
                    });
                    // One wake-up on reconnect. The panel never polls.
                    selected.preview.send_if_modified(|d| d.is_some());
                    online = Some(true);
                    emit(Update::Events { online: true });
                }
                delay = 1;
                cursor = event["cursor"].as_u64().or(cursor);
                let kind = event["type"].as_str().unwrap_or("");
                let payload = &event["payload"];
                if kind.starts_with("message.")
                    && payload["mentioned"] == true
                    && let Some(message) = event["aggregate_id"].as_i64().filter(|id| *id > 0)
                    && let Some(channel) = payload["channel"]
                        .as_u64()
                        .and_then(|v| u32::try_from(v).ok())
                    && let Some(instance) = payload["instance"].as_str()
                {
                    let destination = rble_core::chat::Destination {
                        channel,
                        instance: instance.into(),
                        topic: payload["topic"].as_i64(),
                    };
                    if destination.valid() && selected.note_mention(&destination, message) {
                        emit(Update::Mention {
                            destination,
                            message,
                        });
                    }
                }
                #[cfg(not(target_os = "ios"))]
                if kind == "release.changed"
                    && event["payload"]["channel"] == rble_core::updates::channel().name()
                {
                    emit(Update::ReleaseChanged);
                }
                if matches!(kind, "config.changed" | "profile.level_changed")
                    || kind.starts_with("role.")
                {
                    theme.send_replace(());
                }
                if kind == "directory.changed"
                    || kind.starts_with("role.")
                    || kind.starts_with("permission.")
                {
                    changes.send_modify(|v| v.full = v.full.wrapping_add(1));
                    selected.preview.send_if_modified(|d| d.is_some());
                    if event["payload"]["access"] == true {
                        tx.send(Command::Refresh)
                            .await
                            .map_err(|_| Error::Disconnected)?;
                    }
                } else if kind.starts_with("message.")
                    || kind.starts_with("topic.")
                    || kind == "direct.read"
                {
                    let visible = selected
                        .current
                        .borrow()
                        .as_ref()
                        .is_some_and(|d| event["payload"]["channel"] == d.channel);
                    if kind.starts_with("message.") && payload["topic"].is_null() {
                        selected.preview.send_if_modified(|target| {
                            target.as_ref().is_some_and(|d| {
                                payload["channel"] == d.channel && payload["instance"] == d.instance
                            })
                        });
                    }
                    changes.send_modify(|v| {
                        if visible {
                            v.active = v.active.wrapping_add(1)
                        }
                    });
                } else if matches!(
                    kind,
                    "presence.changed" | "channel.read" | "appearance.changed"
                ) {
                    changes.send_modify(|_| {});
                }
                if matches!(kind, "file.added" | "file.removed")
                    && let Some(channel) = event["payload"]["channel"]
                        .as_u64()
                        .and_then(|v| u32::try_from(v).ok())
                {
                    emit(Update::Files {
                        event: super::FileEvent::Changed { channel },
                    })
                }
                if kind == "appearance.changed"
                    && let Some(id) = event["aggregate_id"].as_i64().filter(|n| *n > 0)
                {
                    voice.send_modify(|v| v.refresh_cards(Some(id)));
                }
                if kind.starts_with("cosmetics.") {
                    let _ = tx.try_send(Command::Inventory);
                }
                if kind.starts_with("cosmetics.")
                    || kind.starts_with("role.")
                    || kind.starts_with("profile.")
                {
                    let _ = tx.try_send(Command::Refresh);
                }
                if kind.starts_with("session.") {
                    let _ = tx.try_send(Command::Devices);
                }
            },
            Err(Error::Revoked) => return Err(Error::Revoked),
            Err(_) => {}
        }
        if online != Some(false) {
            changes.send_modify(|v| v.online = false);
            emit(Update::Events { online: false });
            online = Some(false);
        }
        sleep(Duration::from_secs(delay)).await;
        delay = (delay * 2).min(30);
    }
}

async fn inventory(session: &Session, emit: &Emit) -> Result<()> {
    #[cfg(any(target_os = "macos", windows))]
    let inventory = session.wardrobe().await?;
    #[cfg(not(any(target_os = "macos", windows)))]
    let inventory = session.inventory().await?;
    let equipped = inventory
        .equipment
        .as_object()
        .ok_or(Error::Protocol)?
        .values()
        .filter_map(|v| v.as_array())
        .flatten()
        .filter_map(|v| v["grant_id"].as_i64())
        .collect();
    emit(Update::Inventory {
        items: inventory.grants,
        equipped,
    });
    Ok(())
}

async fn requests_loop(
    mut rx: mpsc::Receiver<Command>,
    session: &Session,
    emit: &Emit,
    voice: &watch::Sender<Intent>,
) -> Result<()> {
    while let Some(command) = rx.recv().await {
        let management = matches!(
            &command,
            Command::Manage { .. }
                | Command::AdminDirectory
                | Command::ChannelProfile { .. }
                | Command::ConfigureChannel { .. }
                | Command::Layout { .. }
                | Command::CreateForum { .. }
                | Command::CreateChannel { .. }
                | Command::ArchiveChannel { .. }
        );
        let result = async {
            match command {
                Command::Forward {
                    request,
                    destination,
                    upload_id,
                    video,
                } => {
                    use rble_core::chat::{Attachment, Draft, Send, nonce};
                    let file = if video {
                        Attachment::Video { upload_id }
                    } else {
                        Attachment::Image { upload_id }
                    };
                    let posted = if destination.valid() && upload_id > 0 {
                        session
                            .send_message(
                                destination,
                                &Send {
                                    nonce: nonce(),
                                    reply_to: None,
                                    body: Draft {
                                        attachments: Some(vec![file]),
                                        ..Default::default()
                                    },
                                },
                            )
                            .await
                    } else {
                        Err(Error::Protocol)
                    };
                    emit(Update::Forward {
                        request,
                        success: posted.is_ok(),
                    });
                    posted?;
                    emit(Update::Notice {
                        message: "已转发。",
                    });
                }
                Command::Manage { request, action } => match session.administer(*action).await {
                    Ok(data) => emit(Update::Management {
                        request,
                        data: Some(data),
                    }),
                    Err(err) => {
                        emit(Update::Management {
                            request,
                            data: None,
                        });
                        return Err(err);
                    }
                },
                Command::AdminDirectory => admin_directory(session, emit).await?,
                Command::ChannelProfile { instance } => emit(Update::ChannelProfile {
                    channel: Box::new(session.channel_profile(&instance).await?),
                }),
                Command::ConfigureChannel { instance, profile } => {
                    let channel = session.configure_channel(&instance, &profile).await?;
                    emit(Update::ChannelProfile {
                        channel: Box::new(channel),
                    });
                    admin_directory(session, emit).await?;
                    emit(Update::AdminFeedback {
                        success: true,
                        message: "频道设置已保存。",
                    });
                }
                Command::Layout { layout } => {
                    session.layout(&layout).await?;
                    admin_directory(session, emit).await?;
                    emit(Update::AdminFeedback {
                        success: true,
                        message: "频道排序和默认频道已保存。",
                    });
                }
                Command::CreateForum { name } => {
                    channel_job(session, session.create_forum(&name).await?, emit).await?;
                }
                Command::CreateChannel { name } => {
                    channel_job(session, session.create_channel(&name).await?, emit).await?;
                }
                Command::ArchiveChannel { instance } => {
                    channel_job(session, session.archive_channel(&instance).await?, emit).await?;
                }
                Command::MemberCard { request, member } => {
                    // Read-only. Opening a card never creates or marks a conversation read.
                    let result = session.members(&[member]).await;
                    let card = result
                        .ok()
                        .and_then(|v| v.into_iter().find(|c| c.id == member));
                    emit(Update::MemberCard {
                        request,
                        card: card.map(Box::new),
                    });
                }
                Command::Away { away } => {
                    let user = session.set_away(away).await?;
                    emit(Update::Account {
                        user: Box::new(user),
                    });
                }
                Command::Profile {
                    request,
                    nickname,
                    bio,
                } => {
                    let result = session.edit_profile(&nickname, &bio).await;
                    match result {
                        Ok(profile) => emit(Update::Account {
                            user: Box::new(profile),
                        }),
                        Err(e) => {
                            emit(Update::ProfileResult {
                                request,
                                success: false,
                            });
                            return Err(e);
                        }
                    }
                    emit(Update::ProfileResult {
                        request,
                        success: true,
                    });
                    emit(Update::Notice {
                        message: "个人资料已保存。",
                    });
                }
                Command::Refresh => {
                    emit(Update::Account {
                        user: Box::new(session.profile().await?),
                    });
                    voice.send_modify(|v| v.refresh_cards(None));
                }
                Command::Devices => emit(Update::Devices {
                    items: session.devices().await?,
                }),
                Command::Revoke { id } => {
                    session.revoke(&id).await?;
                    emit(Update::Devices {
                        items: session.devices().await?,
                    });
                }
                Command::History { user_id, cursor } => {
                    let user_id = user_id.unwrap_or(session.user.id);
                    let (items, more) = session.connection_page(user_id, cursor).await?;
                    emit(Update::History {
                        user_id,
                        cursor,
                        more,
                        items,
                    });
                }
                Command::Inventory => inventory(session, emit).await?,
                Command::Wear { grant_ids } => {
                    session.wear(&grant_ids).await?;
                    inventory(session, emit).await?;
                    emit(Update::Notice {
                        message: "装扮已更新。",
                    });
                }
                _ => {}
            }
            Ok::<(), Error>(())
        }
        .await;
        match result {
            Err(Error::Revoked) => return Err(Error::Revoked),
            Err(e) if management => emit(Update::AdminFeedback {
                success: false,
                message: Update::error_message(&e),
            }),
            Err(e) => emit(Update::failure(&e)),
            Ok(()) => {}
        }
    }
    Ok(())
}
