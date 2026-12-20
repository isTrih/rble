//! Uses the actual shared event loop. No OS keychain entries or microphone
//! permission requests are created by this test.
use rble_desktop::{Command, Configuration, Desktop, Options, Update};
use std::{
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};
#[track_caller]
fn next(rx: &mpsc::Receiver<Update>, mut until: impl FnMut(&Update) -> bool) -> Update {
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut voice = ("unchanged", false);
    loop {
        let event = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|_| panic!("UI event timeout voice={} udp={}", voice.0, voice.1));
        if let Update::Voice { phase, room } = &event {
            voice = (*phase, room.as_ref().is_some_and(|r| r.udp));
        }
        if let Update::Failure { message }
        | Update::AdminFeedback {
            success: false,
            message,
        } = event
        {
            let cause = match message {
                "操作太频繁，请稍后再试。" => "rate",
                "请先进入对应语音频道。" => "stale-channel",
                "没有执行这项操作的权限。" => "denied",
                "服务暂时不可用，请稍后再试。" => "server",
                "服务器返回的数据不符合 Rble 协议。" => "protocol",
                "当前内容有冲突，请刷新后重试。" => "conflict",
                "邀请码无效、已过期或已用完。" => "invite",
                "无法建立安全连接，请检查网络、地址和证书。" => "network",
                "连接超时，请检查网络后重试。" => "timeout",
                _ => "client",
            };
            panic!("Test stopped {cause}");
        }
        if until(&event) {
            return event;
        }
    }
}
#[test]
#[ignore = "requires deploy/verify-media.ts --voice with a fresh TLS registry and RustFS"]
fn file_manager_transfers_in_voice_and_cancels_on_logout() {
    use rble_desktop::{FileAction, FileEvent, storage::Phase};
    let root = PathBuf::from(std::env::var_os("RBLE_MEDIA_TEST_ROOT").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel();
    let app = Desktop::start(
        Configuration {
            directory: dir.path().into(),
            loopback_ca: Some(std::fs::read(root.join("certificates/ca.pem")).unwrap()),
        },
        move |u| {
            let _ = tx.send(u);
        },
    )
    .unwrap();
    let send = |cmd| assert!(app.dispatch(cmd));
    let command = |request, action| {
        send(Command::Files {
            request,
            action: Box::new(action),
        })
    };
    let list = |request, instance: Option<String>| {
        command(
            request,
            FileAction::List {
                instance,
                before: None,
            },
        );
        let Update::Files {
            event: FileEvent::Listed {
                page: Some(page), ..
            },
        } = next(
            &rx,
            |u| matches!(u,Update::Files{event:FileEvent::Listed{request:r,..}} if *r==request),
        )
        else {
            panic!("missing folder")
        };
        page
    };
    let finished = |request, success| {
        next(
            &rx,
            |u| matches!(u,Update::Files{event:FileEvent::Finished{request:r,success:s,cancelled}}if *r==request&&*s==success&&*cancelled!=success),
        );
    };
    send(Command::Login {
        host: "127.0.0.1".into(),
        username: "local_test_owner".into(),
        password: std::fs::read_to_string(root.join("private/test-owner.local")).unwrap(),
        invite: None,
        remember: false,
    });
    next(&rx, |u| matches!(u, Update::Account { .. }));
    send(Command::Audio {
        options: Options {
            muted: true,
            deaf: true,
            ..Default::default()
        },
    });
    let folders = list(1, None);
    let key = folders
        .folders
        .iter()
        .find(|f| f.channel == 0)
        .unwrap()
        .instance
        .clone();
    assert!(list(2, Some(key.clone())).current.unwrap().can_upload);
    let original = dir.path().join("original");
    let body = vec![0x38u8; (1 << 20) + 123];
    std::fs::write(&original, &body).unwrap();
    let upload = || FileAction::Upload {
        instance: key.clone(),
        name: "任意文件.bin".into(),
        path: original.clone(),
    };
    send(Command::Join { channel: Some(0) });
    let Update::Voice {
        room: Some(first), ..
    } = next(&rx, |u| matches!(u,Update::Voice{room:Some(r),..} if r.udp))
    else {
        unreachable!()
    };
    command(3, upload());
    next(
        &rx,
        |u| matches!(u,Update::Files{event:FileEvent::Progress{request:3,state}} if state.phase==Phase::Preparing),
    );
    command(3, FileAction::Cancel);
    finished(3, false);
    command(4, upload());
    next(
        &rx,
        |u| matches!(u,Update::Files{event:FileEvent::Progress{request:4,state}} if state.phase==Phase::Preparing),
    );
    finished(4, true);
    let page = list(5, Some(key.clone()));
    let id = page
        .files
        .iter()
        .find(|f| f.name == "任意文件.bin")
        .unwrap()
        .id;
    let path = dir.path().join("save");
    command(
        6,
        FileAction::Download {
            instance: key.clone(),
            id,
            path: path.clone(),
        },
    );
    // The transfer and channel move can finish in either order. Neither
    // waits for hangup, and an unchanged voice state emits no extra event.
    send(Command::Join { channel: Some(101) });
    let (mut moved, mut saved) = (false, false);
    next(&rx, |u| {
        match u {
            Update::Voice { room: Some(r), .. } if r.current == 101 && r.udp => {
                assert_eq!(r.session, first.session);
                moved = true;
            }
            Update::Files {
                event:
                    FileEvent::Finished {
                        request: 6,
                        success,
                        cancelled,
                    },
            } => {
                assert!(*success && !*cancelled);
                saved = true;
            }
            _ => {}
        }
        moved && saved
    });
    assert!(std::fs::read(path).unwrap() == body);
    command(
        7,
        FileAction::Remove {
            instance: key.clone(),
            id,
        },
    );
    finished(7, true);
    assert!(!list(8, Some(key.clone())).files.iter().any(|f| f.id == id));
    command(9, upload());
    next(
        &rx,
        |u| matches!(u,Update::Files{event:FileEvent::Progress{request:9,state}} if state.phase==Phase::Preparing),
    );
    send(Command::Logout);
    next(&rx, |u| matches!(u, Update::SignedOut));
    assert!(!rx.try_iter().any(|u| matches!(
        u,
        Update::Files {
            event: FileEvent::Finished {
                request: 9,
                success: true,
                ..
            }
        }
    )));
}

#[test]
#[ignore = "requires a private TLS sandbox without object storage"]
fn local_cache_remains_manageable_without_s3() {
    use rble_desktop::{MediaAction, MediaEvent};
    use sha2::{Digest, Sha256};
    let root = PathBuf::from(std::env::var_os("RBLE_TEST_ROOT").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel();
    let app = Desktop::start(
        Configuration {
            directory: dir.path().into(),
            loopback_ca: Some(std::fs::read(root.join("certificates/ca.pem")).unwrap()),
        },
        move |u| {
            let _ = tx.send(u);
        },
    )
    .unwrap();
    assert!(app.dispatch(Command::Login {
        host: "127.0.0.1".into(),
        username: format!("ui_{}", &chat::nonce()[..12]),
        password: chat::nonce(),
        invite: Some(std::fs::read_to_string(root.join("private/member.invite")).unwrap()),
        remember: false
    }));
    let Update::Account { user } = next(&rx, |u| matches!(u, Update::Account { .. })) else {
        unreachable!()
    };
    next(&rx, |u| {
        matches!(
            u,
            Update::Media {
                event: MediaEvent::Ready { enabled: false, .. }
            }
        )
    });
    let key = format!("{:x}", Sha256::digest(format!("127.0.0.1:{}", user.id)));
    let cache = dir.path().join("previews").join(key);
    std::fs::create_dir_all(&cache).unwrap();
    let file = cache.join(format!("{}.media", "a".repeat(64)));
    std::fs::write(&file, b"cached").unwrap();
    for (clear, expected) in [(false, 6), (true, 0)] {
        assert!(app.dispatch(Command::Media {
            action: Box::new(MediaAction::Cache { clear })
        }));
        next(&rx, |u| {
            matches!(u, Update::Media {
            event: MediaEvent::Cache { bytes: Some(bytes) }
        } if *bytes == expected)
        });
        assert_eq!(file.exists(), !clear);
    }
    assert!(app.dispatch(Command::Logout));
    next(&rx, |u| matches!(u, Update::SignedOut));
}

#[test]
#[ignore = "requires private TLS sandbox"]
fn native_state_transitions() {
    let root = PathBuf::from(std::env::var_os("RBLE_TEST_ROOT").expect("sandbox"));
    let dir = tempfile::tempdir().unwrap();
    let config = Configuration {
        directory: dir.path().into(),
        loopback_ca: Some(std::fs::read(root.join("certificates/ca.pem")).unwrap()),
    };
    let invite = std::fs::read_to_string(root.join("private/member.invite")).unwrap();
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let username = format!("ui_{unique:x}");
    let password = format!("{unique:x}_local_test");
    let (tx, rx) = mpsc::channel();
    let app = Desktop::start(config, move |state| {
        let _ = tx.send(state);
    })
    .unwrap();
    next(
        &rx,
        |e| matches!(e,Update::Ready{host,resumable:false} if host=="127.0.0.1"),
    );
    assert!(app.dispatch(Command::CheckConnection {
        request: 41,
        host: "127.0.0.1".into()
    }));
    let report = next(
        &rx,
        |u| matches!(u, Update::ConnectionCheck { request: 41, accounts, voice, udp: Some(udp) } if accounts.ok && voice.ok && udp.ok),
    );
    let json = serde_json::to_string(&report).unwrap();
    for field in ["host", "user", "device", "token", "127.0.0.1"] {
        assert!(!json.contains(field));
    }
    assert!(app.dispatch(Command::CancelCheck));
    let login = |invite| Command::Login {
        host: "127.0.0.1".into(),
        username: username.clone(),
        password: password.clone(),
        invite,
        remember: false,
    };
    assert!(app.dispatch(login(Some(invite))));
    next(
        &rx,
        |e| matches!(e,Update::Account{user} if user.username==username),
    );
    next(&rx, |e| matches!(e, Update::Events { online: true }));
    assert!(!app.dispatch(Command::CheckConnection {
        request: 42,
        host: "127.0.0.1".into()
    }));
    assert!(app.dispatch(Command::Profile {
        request: 31,
        nickname: "山雀 👩‍💻".into(),
        bio: "一起打游戏".into()
    }));
    next(
        &rx,
        |e| matches!(e,Update::Account{user} if user.nickname=="山雀 👩‍💻"),
    );
    next(&rx, |e| {
        matches!(
            e,
            Update::ProfileResult {
                request: 31,
                success: true
            }
        )
    });
    assert!(app.dispatch(Command::Audio {
        options: Options {
            deaf: true,
            ..Options::listen_only()
        }
    }));
    assert!(app.dispatch(Command::Join { channel: None }));
    let event = next(
        &rx,
        |e| matches!(e,Update::Voice{room:Some(r),..} if r.udp && r.members.iter().any(|m|m.display=="山雀 👩‍💻" && m.member.self_deafened)),
    );
    let json = serde_json::to_string(&event).unwrap();
    assert!(!json.contains("\"ip\"") && !json.contains("grant_id") && !json.contains("device_id"));
    assert!(app.dispatch(Command::Diagnostics));
    next(
        &rx,
        |e| matches!(e, Update::Quality { state } if state.network.udp_rtt_ms.is_some() && state.network.udp_fallbacks == 0 && state.network.local_send_drops == 0 && state.network.local_receive_drops == 0 && state.playback.concealed_ms==0 && state.playback.received_ms==0),
    );
    assert!(app.dispatch(Command::Devices));
    next(
        &rx,
        |e| matches!(e,Update::Devices{items} if items.iter().any(|d|d.current)),
    );
    assert!(app.dispatch(Command::Inventory));
    next(
        &rx,
        |e| matches!(e,Update::Inventory{items,equipped} if items.is_empty() && equipped.is_empty()),
    );
    assert!(app.dispatch(Command::History {
        user_id: None,
        cursor: 0
    }));
    next(
        &rx,
        |e| matches!(e,Update::History{items,..} if items.iter().any(|r|r.source=="voice" && !r.ip.is_empty())),
    );
    // Hold a real SQLite writer lock. The session task will stall for up
    // to two seconds saving a volume change. The live voice task must still
    // switch transport and disconnect without waiting for that writer.
    let locker = rusqlite::Connection::open(dir.path().join("client.sqlite")).unwrap();
    locker.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert!(app.dispatch(Command::Level {
        member: 2_147_483_647,
        percent: 135
    }));
    std::thread::sleep(Duration::from_millis(80));
    let switch = Instant::now();
    assert!(app.dispatch(Command::Tunnel { enabled: true }));
    next(
        &rx,
        |e| matches!(e,Update::Voice {room: Some(r),..} if !r.udp),
    );
    let offline = Instant::now();
    assert!(app.dispatch(Command::Leave));
    next(&rx, |e| {
        matches!(
            e,
            Update::Voice {
                room: None,
                phase: "offline"
            }
        )
    });
    let elapsed = switch.elapsed();
    let disconnect = offline.elapsed();
    locker.execute_batch("ROLLBACK").unwrap();
    drop(locker);
    eprintln!("Controls under SQLite contention: TCP + leave {elapsed:?}, leave {disconnect:?}");
    assert!(elapsed < Duration::from_millis(500));
    assert!(app.dispatch(Command::Logout));
    next(&rx, |e| matches!(e, Update::SignedOut));
    assert!(app.dispatch(login(None)));
    next(
        &rx,
        |e| matches!(e,Update::Account{user} if user.nickname=="山雀 👩‍💻"),
    );
    assert!(app.dispatch(Command::Logout));
    next(&rx, |e| matches!(e, Update::SignedOut));
    // Include newly created diagnostic and media subdirectories in the privacy check.
    drop(app);
    let mut pending = vec![dir.path().to_owned()];
    while let Some(path) = pending.pop() {
        let kind = std::fs::symlink_metadata(&path).unwrap().file_type();
        if kind.is_dir() {
            pending.extend(std::fs::read_dir(path).unwrap().map(|f| f.unwrap().path()));
            continue;
        }
        assert!(kind.is_file());
        let bytes = std::fs::read(path).unwrap();
        for sensitive in [password.as_bytes(), username.as_bytes(), "山雀".as_bytes()] {
            assert!(
                !bytes
                    .windows(sensitive.len())
                    .any(|chunk| chunk == sensitive)
            );
        }
    }
}

use rble_desktop::{
    ChatAction, ChatRequest,
    chat::{self, Draft, Snapshot},
};

#[track_caller]
fn timeline(rx: &mpsc::Receiver<Update>, check: impl Fn(&Snapshot) -> bool) -> Box<Snapshot> {
    let Update::Messages {
        snapshot: Some(data),
        ..
    } = next(
        rx,
        |e| matches!(e,Update::Messages{snapshot:Some(s), ..} if check(s)),
    )
    else {
        unreachable!()
    };
    data
}
fn participant(
    root: &std::path::Path,
) -> (
    Desktop,
    mpsc::Receiver<Update>,
    u32,
    String,
    tempfile::TempDir,
) {
    let dir = tempfile::tempdir().unwrap();
    let config = Configuration {
        directory: dir.path().into(),
        loopback_ca: Some(std::fs::read(root.join("certificates/ca.pem")).unwrap()),
    };
    let (tx, rx) = mpsc::channel();
    let app = Desktop::start(config, move |u| {
        let _ = tx.send(u);
    })
    .unwrap();
    let username = format!("ui_{}", &chat::nonce()[..12]);
    let password = chat::nonce();
    assert!(app.dispatch(Command::Login {
        host: "127.0.0.1".into(),
        username,
        password,
        invite: Some(std::fs::read_to_string(root.join("private/member.invite")).unwrap()),
        remember: true
    }));
    let Update::Account { user } = next(&rx, |u| matches!(u, Update::Account { .. })) else {
        unreachable!()
    };
    next(&rx, |u| matches!(u, Update::Events { online: true }));
    assert!(app.dispatch(Command::Audio {
        options: Options {
            deaf: true,
            push_to_talk: true,
            ..Default::default()
        }
    }));
    assert!(app.dispatch(Command::RefreshCommunity));
    let Update::Community { items } = next(
        &rx,
        |u| matches!(u,Update::Community{items} if items.iter().any(|p|p.id==Some(0)&&p.preview.can_browse)),
    ) else {
        unreachable!()
    };
    let root = items.iter().find(|p| p.id == Some(0)).unwrap();
    assert!(app.dispatch(Command::Browse {
        destination: Some(chat::Destination {
            channel: 0,
            instance: root.instance.clone(),
            topic: None
        })
    }));
    let view = timeline(&rx, |s| s.channel.id == 0 && s.access.send);
    assert!(app.dispatch(Command::Join { channel: None }));
    (app, rx, user.id as u32, view.channel.instance, dir)
}
#[test]
#[ignore = "needs the disposable voice, storage and account fixture"]
fn live_client_config_follows_ws_and_keeps_udp() {
    use rble_core::{Client, Device, ServerAddress, admin::Operation};
    use serde_json::json;
    let root = PathBuf::from(std::env::var_os("RBLE_MEDIA_TEST_ROOT").unwrap());
    let (app, rx, member, _, _dir) = participant(&root);
    let Update::Voice {
        room: Some(initial),
        ..
    } = next(&rx, |u| matches!(u,Update::Voice{room:Some(r),..} if r.udp))
    else {
        unreachable!()
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async{
        let client=Client::new(ServerAddress::new("127.0.0.1").unwrap(),Some(&std::fs::read(root.join("certificates/ca.pem")).unwrap())).unwrap();
        let key=std::fs::read_to_string(root.join("private/test-owner.local")).unwrap();
        let owner=client.login("local_test_owner",key.trim(),&Device::native("config-live".into())).await.unwrap();
        let previous=owner.administer(Operation::ClientConfig).await.unwrap();
        let revision=previous["revision"].as_u64().unwrap();
        let current=owner.client_config(None).await.unwrap().unwrap();
        assert!(owner.client_config(Some(&current)).await.unwrap().is_none());
        let body=json!({"expected_revision":revision,"rules":[{"id":"live",
            "target":{"kind":"user","account":member},
            "settings":{"welcome":"频道活动","features":{"member_quality":false},"colors":{"accent":"#003366"}}}]});
        let preview=owner.administer(Operation::PreviewConfig{body:json!({"rules":[{"id":"my-device",
            "target":{"kind":"device","account":owner.user.id,"device_id":"config-live"},
            "settings":{"welcome":"仅预览"}}]})}).await.unwrap();
        assert_eq!(preview["snapshot"]["settings"]["welcome"],"仅预览");
        owner.administer(Operation::PublishConfig{body}).await.unwrap();
        next(&rx,|u|matches!(u,Update::Appearance{theme} if theme.welcome=="频道活动"&&theme.accent==Some(0x003366)&& !theme.member_quality));
        assert!(owner.client_config(None).await.unwrap().unwrap().settings.welcome.is_none());
        use rble_core::upload::{Encoded,Purpose};
        use webp::{AnimEncoder,AnimFrame,WebPConfig};
        let settings=WebPConfig::new().unwrap();
        let mut animation=AnimEncoder::new(32,16,&settings);
        let red=[255,0,0,255].repeat(512);
        let blue=[0,0,255,255].repeat(512);
        animation.add_frame(AnimFrame::from_rgba(&blue,32,16,0));
        animation.add_frame(AnimFrame::from_rgba(&red,32,16,150));
        let path=root.join("motion.webp");
        std::fs::write(&path,animation.encode().to_vec()).unwrap();
        let base=root.join("cloud.webp");
        std::fs::write(&base,webp::Encoder::from_rgba(&blue,32,16).encode_lossless().to_vec()).unwrap();
        let file=|path,duration_ms| Encoded{path,mime:"image/webp".into(),width:32,height:16,duration_ms};
        let art=owner.upload(Purpose::Cosmetic,None,file(base,0),Some(file(path,300))).await.unwrap();
        let icon=owner.upload(Purpose::Icon,None,Encoded{path:root.join("tiny.png"),mime:"image/png".into(),
            width:1,height:1,duration_ms:0},None).await.unwrap();
        let rules=json!([{"id":"art","target":{"kind":"user","account":member},"settings":{
            "splash":{"static_key":art.objects[0].key},
            "background":{"static_key":art.objects[0].key,"animated_key":art.objects[1].key},
            "icon":{"preset_icon_id":"mint","custom_icon_key":icon.objects[0].key}}}]);
        for expected in [revision+1,revision+2] {
            owner.administer(Operation::PublishConfig{body:json!({"expected_revision":expected,"rules":rules})}).await.unwrap();
            let Update::Appearance{theme}=next(&rx,|u|matches!(u,Update::Appearance{theme} if theme.revision as u64==expected+1&&theme.motion.is_some())) else {unreachable!()};
            assert!(theme.splash.is_some() && theme.splash==theme.background);
            assert!(theme.custom_icon.as_ref().unwrap().is_file());
            let sheet=&theme.motion.as_ref().unwrap().path;
            assert!(sheet.is_file());
            if expected == revision+1 {
                // Missing derivatives must rebuild from the verified compressed
                // source, even across a new configuration and a new reader.
                std::fs::remove_file(sheet).unwrap();
                std::fs::remove_file(theme.background.as_ref().unwrap()).unwrap();
            }
            assert_eq!(theme.preset_icon_id,"mint");
        }
        // The same upload now appears in three roles and at several resolutions.
        // The outer loopback CDN asserts that no additional objects were fetched.
        use rble_desktop::{MediaAction,MediaEvent,DecorationKey};
        let descriptor=json!({"static_key":art.objects[0].key,"static_format":"webp",
            "animated_key":art.objects[1].key,"animated_format":"animated_webp",
            "width":32,"height":16,"render":{"looping":true,"opacity":0.8}});
        let load=|key:DecorationKey|{
            assert!(app.dispatch(Command::Media{action:Box::new(MediaAction::Decoration{key})}));
            let Update::Media{event:MediaEvent::Decoration{artwork,..}}=next(&rx,|update|
                matches!(update,Update::Media{event:MediaEvent::Decoration{key:k,..}} if *k==key)) else {unreachable!()};
            artwork
        };
        let mut keys=Vec::new();
        for (kind,style) in [
            ("chat_bubble",json!({"insets":[3,4,3,4],"padding":[6,8,6,8],"text_color":"#163045",
                "link_color":"#2355CC","corner":descriptor})),
            ("avatar_frame",json!({"layers":[descriptor],"scale":1.1,"offset":[2,1]})),
            ("badge",json!({})),
            ("title",json!({"text":"深海","color":"#ffffff","gradient":["#245183","#9278B2"]})),
            ("profile_background",json!({})),("ui_background",json!({})),("avatar",json!({}))
        ]{
            let out=owner.administer(Operation::Cosmetic{id:None,body:json!({
                "name":kind,"kind":kind,"asset":descriptor,"style":style
            })}).await.unwrap();
            let catalog=owner.administer(Operation::List{resource:rble_core::admin::List::Catalog,cursor:0,q:String::new(),user:None}).await.unwrap();
            let item=catalog["items"].as_array().unwrap().iter().find(|v| v["id"]==out["id"]).unwrap();
            let key=DecorationKey{asset_id:item["asset_id"].as_i64().unwrap(),revision:1,motion:false};
            let first=load(key).unwrap();
            assert_eq!(first.kind,kind);
            assert!(first.base.path.is_file() && first.base.motion.is_none() && first.can_animate);
            let animated=load(DecorationKey{motion:true,..key}).unwrap();
            assert!(animated.base.motion.unwrap().path.is_file());
            assert_eq!(animated.base.path,first.base.path);
            match kind{
                "chat_bubble"=>{
                    assert_eq!(animated.insets,Some([3,4,3,4]));
                    assert_eq!(animated.text_color,Some(0x163045));
                    assert!(animated.corner.unwrap().motion.is_some());
                }
                "avatar_frame"=>{
                    assert_eq!(animated.layers.len(),1);
                    assert!(animated.layers[0].motion.is_some());
                    assert_eq!(animated.base.dx,2./32.);
                }
                "title"=>{
                    assert_eq!(animated.gradient,[0x245183,0x9278B2]);
                    assert!(animated.text_color.unwrap() < 0x555555);
                }
                _=>{}
            }
            assert!(load(DecorationKey{revision:2,..key}).is_none());
            keys.push(key);
        }
        owner.administer(Operation::RemoveMedia{id:art.id as u64}).await.unwrap();
        for key in keys{assert!(load(key).is_none());}
        next(&rx, |u|matches!(u,Update::Appearance{theme} if theme.revision as u64==revision+3 &&
            theme.custom_icon.is_some()&&theme.motion.is_none()&&theme.splash.is_none()&&theme.background.is_none()));
        owner.administer(Operation::RestoreConfig{expected_revision:revision+3,revision}).await.unwrap();
        next(&rx,|u|matches!(u,Update::Appearance{theme} if theme.revision as u64==revision+4&&theme.member_quality&&theme.welcome.is_empty()));
        owner.administer(Operation::RemoveMedia{id:icon.id as u64}).await.unwrap();
        owner.logout().await.unwrap();
    });
    assert!(app.dispatch(Command::Join { channel: Some(101) }));
    next(&rx, |u| {
        matches!(u,Update::Voice{room:Some(r),..} if r.udp && r.session==initial.session&&r.current==101
        && r.members.iter().any(|m|m.member.session==r.session&&m.member.self_muted&&m.member.self_deafened))
    });
    assert!(app.dispatch(Command::Logout));
    next(&rx, |u| matches!(u, Update::SignedOut));
}
#[test]
#[ignore = "restarts both containers in the dedicated loopback TLS sandbox"]
fn reconnect_after_pair_restart_keeps_voice_and_chat_separate() {
    let root = PathBuf::from(std::env::var_os("RBLE_TEST_ROOT").unwrap());
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    assert_eq!(
        root.canonicalize().unwrap(),
        workspace.join(".local/sandbox").canonicalize().unwrap()
    );
    let (app, rx, member, instance, _directory) = participant(&root);
    let joined = |event: &Update| {
        matches!(event, Update::Voice { room: Some(room), .. }
            if room.current == 101 && room.udp && room.members.iter().any(|p|
                p.member.session == room.session && p.member.user_id == Some(member)
                && p.member.self_muted && p.member.self_deafened))
    };
    assert!(app.dispatch(Command::Join { channel: Some(101) }));
    next(&rx, joined);
    let mut restart = std::process::Command::new("bun");
    restart
        .current_dir(workspace)
        .args(["deploy/sandbox.ts", "test-reconnect"])
        .env("RBLE_TEST_MEMBER", member.to_string());
    if std::env::var_os("RBLE_TEST_CZDB").is_some() {
        restart.arg("--czdb");
    }
    // Leave the client running. Never resubmit credentials or send a Join.
    let task = std::thread::spawn(move || restart.output().unwrap().status.success());
    let deadline = Instant::now() + Duration::from_secs(90);
    let (mut lost_ws, mut lost_voice) = (None, None);
    let (mut online, mut voice) = (None, None);
    while online.is_none() || voice.is_none() {
        let event = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("valid session did not recover automatically");
        match &event {
            Update::Events { online: false } => {
                lost_ws.get_or_insert_with(Instant::now);
                online = None;
            }
            Update::Events { online: true } if lost_ws.is_some() => online = Some(Instant::now()),
            Update::Voice {
                phase: "reconnecting",
                ..
            } => {
                lost_voice.get_or_insert_with(Instant::now);
                voice = None;
            }
            Update::Voice {
                phase: "offline", ..
            } => panic!("voice retry stopped"),
            Update::Voice {
                room: Some(room), ..
            } if lost_voice.is_some() => {
                assert_eq!(room.current, 101, "displayed an unrelated room");
                if joined(&event) {
                    voice = Some(Instant::now());
                }
            }
            Update::SignedOut => panic!("maintenance signed out an active member"),
            _ => {}
        }
    }
    let restored = Instant::now();
    let text = chat::nonce();
    assert!(app.dispatch(Command::Chat {
        request: Box::new(ChatRequest {
            channel: 0,
            instance: instance.clone(),
            topic: None,
            action: ChatAction::Send {
                message: chat::Send {
                    nonce: chat::nonce(),
                    reply_to: None,
                    body: Draft {
                        text: text.clone(),
                        ..Default::default()
                    }
                }
            }
        })
    }));
    timeline(&rx, |s| {
        s.channel.id == 0
            && s.channel.instance == instance
            && s.messages
                .iter()
                .any(|m| m.content.as_ref().is_some_and(|v| v.text == text))
    });
    eprintln!(
        "Maintenance WS outage {} ms, voice outage {} ms, chat confirmed after {} ms",
        online.unwrap().duration_since(lost_ws.unwrap()).as_millis(),
        voice
            .unwrap()
            .duration_since(lost_voice.unwrap())
            .as_millis(),
        restored.elapsed().as_millis()
    );
    assert!(task.join().unwrap(), "sandbox restart");
    assert!(app.dispatch(Command::Logout));
    next(&rx, |u| matches!(u, Update::SignedOut));
}

#[test]
#[ignore = "requires private TLS sandbox"]
fn two_clients_voice_bound_chat_and_preferences() {
    let root = PathBuf::from(std::env::var_os("RBLE_TEST_ROOT").unwrap());
    let (a, alice, first, key_a, _dir_a) = participant(&root);
    let (b, bob, other, key_b, _dir_b) = participant(&root);
    assert_eq!(key_a, key_b);
    let send = |app: &Desktop, action| {
        assert!(app.dispatch(Command::Chat {
            request: Box::new(ChatRequest {
                topic: None,
                channel: 0,
                instance: key_a.clone(),
                action
            })
        }));
    };
    assert!(a.dispatch(Command::Level {
        member: other,
        percent: 135
    }));
    next(
        &alice,
        |u| matches!(u,Update::Voice{room:Some(r),..} if r.members.iter().any(|m|m.member.user_id==Some(other)&&m.volume==135)),
    );
    // Rapid typing must not publish a stale result over the last query.
    for (request, query) in [(901, "nobody".to_owned()), (902, other.to_string())] {
        assert!(a.dispatch(Command::Targets {
            request,
            instance: Some(key_a.clone()),
            query,
        }));
    }
    let Update::Targets { items, .. } = next(&alice, |u| {
        matches!(u, Update::Targets { request: 902, .. })
    }) else {
        unreachable!()
    };
    let token = items
        .into_iter()
        .find(|c| c.member == Some(i64::from(other)))
        .unwrap()
        .token;
    assert_eq!(token, format!("@{{member:{other}}}"));
    let unique = chat::nonce();
    send(
        &a,
        ChatAction::Send {
            message: chat::Send {
                nonce: chat::nonce(),
                reply_to: None,
                body: Draft {
                    attachments: None,
                    text: format!("**{unique}** 组队 {token}"),
                    card: None,
                },
            },
        },
    );
    let seen = timeline(&bob, |s| {
        s.messages
            .iter()
            .any(|m| m.content.as_ref().is_some_and(|c| c.text.contains(&unique)))
    });
    let message = seen
        .messages
        .iter()
        .find(|m| m.content.as_ref().is_some_and(|c| c.text.contains(&unique)))
        .unwrap();
    let content = message.content.as_ref().unwrap();
    assert!(content.runs[0].bold);
    assert!(
        content
            .runs
            .iter()
            .any(|run| run.mention == Some(chat::Mention::Member(i64::from(other))))
    );
    assert!(content.card.is_none());
    let id = message.id;
    // Check what the other participant can actually find, not server raw text.
    let result = |request| {
        let Update::MessageSearch { result, .. } = next(
            &bob,
            |event| matches!(event, Update::MessageSearch { result,.. } if result.request == request),
        ) else {
            unreachable!()
        };
        result
    };
    send(
        &b,
        ChatAction::Find {
            request: 1,
            query: unique.clone(),
        },
    );
    let found = result(1);
    assert!(found.jump && found.selected == Some(id) && found.total == 1);
    send(
        &b,
        ChatAction::Send {
            message: chat::Send {
                nonce: chat::nonce(),
                reply_to: Some(id),
                body: Draft {
                    attachments: None,
                    text: "收到".into(),
                    card: None,
                },
            },
        },
    );
    timeline(&alice, |s| {
        s.messages.iter().any(|m| {
            m.quote
                .as_ref()
                .is_some_and(|q| q.id == id && q.summary.is_some())
        })
    });
    send(
        &a,
        ChatAction::Edit {
            id,
            nonce: chat::nonce(),
            body: Draft {
                attachments: None,
                text: "改到明天".into(),
                card: None,
            },
        },
    );
    timeline(&bob, |s| {
        s.messages.iter().any(|m| {
            m.quote
                .as_ref()
                .is_some_and(|q| q.id == id && q.summary.as_deref() == Some("改到明天"))
        })
    });
    let edited = result(1);
    assert!(!edited.jump && edited.selected.is_none() && edited.total == 0);
    send(
        &b,
        ChatAction::Find {
            request: 2,
            query: "改到明天".into(),
        },
    );
    assert_eq!(result(2).selected, Some(id));
    send(&a, ChatAction::Withdraw { id });
    timeline(&bob, |s| {
        s.messages.iter().any(|m| {
            m.quote
                .as_ref()
                .is_some_and(|q| q.id == id && q.summary.is_none())
        })
    });
    let removed = result(2);
    assert!(!removed.jump && removed.selected.is_none());
    assert!(a.dispatch(Command::Join { channel: Some(101) }));
    next(
        &alice,
        |u| matches!(u,Update::Voice{room:Some(r),..} if r.current==101 && r.members.iter().any(|p|p.member.session==r.session &&p.member.self_muted&&p.member.self_deafened)),
    );
    // Voice moved, but the selected conversation and its draft remain at root.
    let cross = chat::nonce();
    send(
        &a,
        ChatAction::Send {
            message: chat::Send {
                nonce: chat::nonce(),
                reply_to: None,
                body: Draft {
                    text: cross.clone(),
                    ..Default::default()
                },
            },
        },
    );
    let root_page = timeline(&bob, |s| {
        s.channel.id == 0
            && s.messages
                .iter()
                .any(|m| m.content.as_ref().is_some_and(|v| v.text == cross))
    });
    let last = root_page.messages.last().unwrap().id;
    send(
        &b,
        ChatAction::Remember {
            id: Some(last),
            offset: 75,
        },
    );
    send(
        &b,
        ChatAction::Find {
            request: 3,
            query: cross.clone(),
        },
    );
    assert_eq!(result(3).selected, Some(last));
    assert!(a.dispatch(Command::RefreshCommunity));
    let Update::Community { items } = next(
        &alice,
        |u| matches!(u,Update::Community{items} if items.iter().any(|p|p.id==Some(101) && !p.preview.members.is_empty())),
    ) else {
        unreachable!()
    };
    let target = items.iter().find(|p| p.id == Some(101)).unwrap();
    let browse = chat::Destination {
        channel: 101,
        instance: target.instance.clone(),
        topic: None,
    };
    assert!(a.dispatch(Command::Browse {
        destination: Some(browse.clone())
    }));
    let moved = timeline(&alice, |s| s.channel.id == 101);
    assert!(moved.channel.instance != key_a && moved.messages.iter().all(|m| m.id != id));
    // The native ACL denies 102. Its rejection must restore the previous
    // timeline, with neither mute state changed or another connection.
    assert!(a.dispatch(Command::Join { channel: Some(102) }));
    loop {
        match alice.recv_timeout(Duration::from_secs(5)).unwrap() {
            Update::Failure { message } => {
                assert!(message.contains("频道权限"));
                break;
            }
            Update::Voice { room: Some(r), .. } => assert_ne!(r.current, 102),
            Update::Voice { room: None, .. } => panic!("denied move disconnected voice"),
            _ => {}
        }
    }
    // Rapid changes, including a request for the channel already occupied.
    for channel in [0, 101, 0, 101, 0] {
        assert!(a.dispatch(Command::Join {
            channel: Some(channel)
        }));
    }
    next(
        &alice,
        |u| matches!(u,Update::Voice{room:Some(r),..} if r.current==0),
    );
    assert!(a.dispatch(Command::Join { channel: Some(101) }));
    next(
        &alice,
        |u| matches!(u,Update::Voice{room:Some(r),..} if r.udp&&r.current==101&&r.members.iter().any(|m|m.member.session==r.session&&m.member.self_muted&&m.member.self_deafened)),
    );
    assert!(a.dispatch(Command::Chat {
        request: Box::new(ChatRequest {
            channel: 101,
            topic: None,
            instance: browse.instance.clone(),
            action: ChatAction::Reload
        })
    }));
    timeline(&alice, |s| s.channel.id == 101);
    // Browsing DMs, sending and acknowledging a read must leave both the
    // current voice channel and its device mute state intact.
    let direct = |app: &Desktop, rx: &mpsc::Receiver<Update>, member: u32| {
        assert!(app.dispatch(Command::Direct {
            request: 903,
            member: member.into()
        }));
        let Update::Community { items } = next(
            rx,
            |u| matches!(u,Update::Community{items} if items.iter().any(|p|p.mode==chat::Mode::Direct)),
        ) else {
            unreachable!()
        };
        let Update::Direct {
            destination: Some(d),
            ..
        } = next(rx, |u| matches!(u, Update::Direct { request: 903, .. }))
        else {
            panic!("missing DM")
        };
        assert!(items.iter().any(|p| p.id == Some(d.channel)
            && p.instance == d.instance
            && p.preview.can_browse
            && !p.preview.can_join));
        assert!(app.dispatch(Command::Browse {
            destination: Some(d.clone())
        }));
        timeline(rx, |s| {
            s.channel.instance == d.instance
                && s.channel.profile.mode == chat::Mode::Direct
                && s.access.send
        });
        d
    };
    let dm = direct(&a, &alice, other);
    let dm_post = |app: &Desktop, action| {
        assert!(app.dispatch(Command::Chat {
            request: Box::new(ChatRequest {
                channel: dm.channel,
                instance: dm.instance.clone(),
                topic: None,
                action
            })
        }))
    };
    dm_post(
        &a,
        ChatAction::Send {
            message: chat::Send {
                nonce: chat::nonce(),
                reply_to: None,
                body: Draft {
                    text: "仅两人可见".into(),
                    ..Default::default()
                },
            },
        },
    );
    let sent = timeline(&alice, |s| {
        s.channel.instance == dm.instance && !s.messages.is_empty()
    });
    let mid = sent.messages.last().unwrap().id;
    assert!(sent.peer_read.is_none_or(|id| id < mid));
    let peer = direct(&b, &bob, first);
    assert!(peer == dm);
    dm_post(
        &b,
        ChatAction::Find {
            request: 4,
            query: cross,
        },
    );
    assert_eq!(result(4).total, 0);
    dm_post(&b, ChatAction::Reload);
    let received = timeline(&bob, |s| {
        s.channel.instance == dm.instance && s.messages.last().is_some_and(|p| p.id == mid)
    });
    assert_eq!(
        received
            .messages
            .last()
            .unwrap()
            .content
            .as_ref()
            .unwrap()
            .text,
        "仅两人可见"
    );
    dm_post(&b, ChatAction::Seen { id: mid });
    timeline(&alice, |s| {
        s.channel.instance == dm.instance && s.peer_read == Some(mid)
    });
    assert!(b.dispatch(Command::Browse {
        destination: Some(chat::Destination {
            channel: 0,
            instance: key_a.clone(),
            topic: None
        })
    }));
    let Update::Messages {
        reading: Some(mark),
        ..
    } = next(
        &bob,
        |event| matches!(event, Update::Messages { snapshot: Some(s), .. } if s.channel.instance == key_a),
    )
    else {
        panic!("missing conversation position")
    };
    assert_eq!((mark.id, mark.offset, mark.latest), (last, 75, last));
    assert!(a.dispatch(Command::RefreshCommunity));
    next(
        &alice,
        |u| matches!(u,Update::Community{items} if items.iter().any(|p|p.id==Some(101) && p.preview.members.iter().any(|m|m.id==i64::from(first)))),
    );
    assert!(a.dispatch(Command::Browse {
        destination: Some(browse.clone())
    }));
    timeline(&alice, |s| s.channel.id == 101);
    let old_nonce = chat::nonce();
    send(
        &a,
        ChatAction::Send {
            message: chat::Send {
                nonce: old_nonce.clone(),
                reply_to: None,
                body: Draft {
                    attachments: None,
                    text: "旧频道草稿".into(),
                    card: None,
                },
            },
        },
    );
    next(
        &alice,
        |u| matches!(u,Update::Submission{nonce,success:false} if nonce==&old_nonce),
    );
    for app in [a, b] {
        assert!(app.dispatch(Command::Logout));
    }
    next(&bob, |e| matches!(e, Update::SignedOut));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
#[ignore = "requires deploy/verify-media.ts --community with a disposable local owner"]
async fn delegated_admin_refreshes_without_reopening_the_app() {
    use rble_core::{
        Client, Device, ServerAddress,
        admin::{List, Operation},
    };
    use serde_json::json;
    use zeroize::Zeroizing;

    let root = PathBuf::from(std::env::var_os("RBLE_TEST_ROOT").unwrap());
    let ca = std::fs::read(root.join("certificates/ca.pem")).unwrap();
    let client = Client::new(ServerAddress::new("127.0.0.1").unwrap(), Some(&ca)).unwrap();
    let secret =
        Zeroizing::new(std::fs::read_to_string(root.join("private/test-owner.local")).unwrap());
    let owner = client
        .login("local_test_owner", &secret, &Device::native(chat::nonce()))
        .await
        .unwrap();
    let invite =
        Zeroizing::new(std::fs::read_to_string(root.join("private/member.invite")).unwrap());
    let username = format!("qa_{}", &chat::nonce()[..10]);
    let password = chat::nonce();
    let member = client
        .register(
            &username,
            &password,
            &invite,
            &Device::native(chat::nonce()),
        )
        .await
        .unwrap();
    let role = |id, bits| Operation::Role {
        id,
        body: json!({"name":"Native invitations","priority":25,"permissions":bits}),
    };
    let id = owner.administer(role(None, "8")).await.unwrap()["id"]
        .as_u64()
        .unwrap();
    owner
        .administer(Operation::Assign {
            user: member.user.id as u64,
            role: id,
            grant: true,
        })
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel();
    let app = Desktop::start(
        Configuration {
            directory: dir.path().into(),
            loopback_ca: Some(ca),
        },
        move |update| {
            let _ = tx.send(update);
        },
    )
    .unwrap();
    assert!(app.dispatch(Command::Login {
        host: "127.0.0.1".into(),
        username,
        password,
        invite: None,
        remember: false
    }));
    let invites = |request| Command::Manage {
        request,
        action: Box::new(Operation::List {
            resource: List::Invites,
            cursor: 0,
            q: String::new(),
            user: None,
        }),
    };
    let mask = |user: &rble_core::Identity| user.permissions.parse::<u64>().unwrap();
    next(
        &rx,
        |e| matches!(e,Update::Account{user} if user.roles.contains(&(id as i64)) && mask(user)&8!=0 && mask(user)&2==0),
    );
    next(&rx, |e| matches!(e, Update::Events { online: true }));
    assert!(app.dispatch(invites(1)));
    next(
        &rx,
        |e| matches!(e,Update::Management{request:1,data:Some(page)} if page["invites"].is_array()),
    );
    owner.administer(role(Some(id), "2")).await.unwrap();
    next(
        &rx,
        |e| matches!(e,Update::Account{user} if mask(user)&8==0 && mask(user)&2!=0),
    );
    assert!(app.dispatch(invites(2)));
    next(&rx, |e| {
        matches!(
            e,
            Update::Management {
                request: 2,
                data: None
            }
        )
    });
    // The server must reject the action even if a stale UI sent it.
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(3)),
        Ok(Update::AdminFeedback { success: false, .. })
    ));
    assert!(app.dispatch(Command::Logout));
    owner.logout().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
#[ignore = "requires an initialized TLS sandbox with local owner and channel fixtures"]
async fn public_appearance_refreshes_voice_scrollback_and_pins_without_rejoining() {
    use rble_core::{Client, Device, ServerAddress};
    use serde_json::{Value, json};
    use zeroize::Zeroizing;

    let root = PathBuf::from(std::env::var_os("RBLE_TEST_ROOT").unwrap());
    let ca = std::fs::read(root.join("certificates/ca.pem")).unwrap();
    let client = Client::new(ServerAddress::new("127.0.0.1").unwrap(), Some(&ca)).unwrap();
    let secret =
        Zeroizing::new(std::fs::read_to_string(root.join("private/test-owner.local")).unwrap());
    let admin = client
        .login("local_test_owner", &secret, &Device::native(chat::nonce()))
        .await
        .unwrap();
    drop(secret);
    let http = reqwest::Client::builder()
        .https_only(true)
        .tls_built_in_root_certs(false)
        .add_root_certificate(reqwest::Certificate::from_pem(&ca).unwrap())
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let request = async |method, path: String, body: Value| {
        let mut req = http
            .request(
                method,
                format!("https://127.0.0.1:64739/api/v1/admin/{path}"),
            )
            .bearer_auth(admin.credential());
        if !body.is_null() {
            req = req.json(&body);
        }
        req.send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };
    let owner_voice = admin.voice().await.unwrap();
    // Owner can resume in the last channel used by an earlier QA session.
    owner_voice.sender().join(0).await.unwrap();
    tokio::time::timeout(Duration::from_secs(6), async {
        loop {
            match admin.channel(0, None, None).await {
                Ok(s) => {
                    assert!(s.access.pin);
                    break;
                }
                Err(rble_core::Error::Api(409, _)) => {
                    tokio::time::sleep(Duration::from_millis(40)).await
                }
                Err(e) => panic!("channel not ready: {e}"),
            }
        }
    })
    .await
    .unwrap();
    let (author, alice, id, instance, _dir_a) = participant(&root);
    let (reader, bob, _, _, _dir_b) = participant(&root);
    // Browsing and sending a message no longer wait for the voice handshake.
    // Check continuity only after both users have joined over encrypted UDP.
    for events in [&alice, &bob] {
        next(events, |u| {
            matches!(u, Update::Voice {room:Some(r),..}
            if r.udp && r.current==0 && r.members.iter().any(|p|p.member.user_id==Some(id)))
        });
    }
    let author_id = i64::from(id);
    let post = |action| {
        assert!(author.dispatch(Command::Chat {
            request: Box::new(ChatRequest {
                topic: None,
                channel: 0,
                instance: instance.clone(),
                action
            })
        }))
    };
    post(ChatAction::Send {
        message: chat::Send {
            nonce: chat::nonce(),
            reply_to: None,
            body: Draft {
                attachments: None,
                text: "频道见 🎙️".into(),
                card: None,
            },
        },
    });
    let initial = timeline(&bob, |s| s.messages.iter().any(|m| m.author == author_id));
    let msg = initial
        .messages
        .iter()
        .find(|m| m.author == author_id)
        .unwrap()
        .id;
    admin.pin_message(0, msg, true).await.unwrap();
    let pinned = timeline(&bob, |s| s.pins.iter().any(|m| m.id == msg));
    let revision = pinned.revision;
    let mut title = json!({"kind":"title","name":"频道身份","style":{"text":"👩‍💻 队长"},
        "asset":{"static_key":"titles/leader.avif","static_format":"avif","width":128,"height":64}});
    let item = request(reqwest::Method::POST, "cosmetics".into(), title.clone()).await["id"]
        .as_i64()
        .unwrap();
    let grant = request(
        reqwest::Method::POST,
        format!("users/{author_id}/grants"),
        json!({"cosmetic_id":item}),
    )
    .await["id"]
        .as_i64()
        .unwrap();
    next(
        &alice,
        |u| matches!(u,Update::Inventory{items,..} if items.iter().any(|i|i.grant_id==grant)),
    );

    let mut latest = initial
        .messages
        .iter()
        .find(|m| m.author == author_id)
        .unwrap()
        .profile_revision;
    let mut check = |want: Option<&str>| {
        let shown = |gear: &rble_desktop::Equipment| {
            gear.get("title")
                .and_then(|items| items.first())
                .and_then(|c| c.label.as_deref())
                == want
        };
        let (mut room, mut history) = (false, false);
        next(&bob, |event| {
            match event {
                Update::Voice { room: Some(r), .. } => {
                    assert!(r.udp && r.current == 0);
                    room = r
                        .members
                        .iter()
                        .any(|p| p.member.user_id == Some(id) && shown(&p.equipment));
                }
                Update::Messages {
                    snapshot: Some(s), ..
                } => {
                    assert_eq!(s.revision, revision);
                    let both = [&s.messages, &s.pins]
                        .map(|list| list.iter().find(|m| m.id == msg).unwrap());
                    if both
                        .iter()
                        .all(|m| m.profile_revision > latest && shown(&m.equipment))
                    {
                        assert_eq!(both[0].profile_revision, both[1].profile_revision);
                        latest = both[0].profile_revision;
                        history = true;
                    }
                }
                Update::Voice { room: None, .. } | Update::Messages { snapshot: None, .. } => {
                    panic!("visit interrupted")
                }
                _ => return false,
            }
            let json = serde_json::to_string(event).unwrap();
            for private in ["grant_id", "expires_at", "device_id", "\"ip\""] {
                assert!(!json.contains(private));
            }
            room && history
        });
    };
    assert!(author.dispatch(Command::Wear {
        grant_ids: vec![grant]
    }));
    check(Some("👩‍💻 队长"));
    title["style"]["text"] = json!("领航员");
    request(
        reqwest::Method::PUT,
        format!("cosmetics/{item}"),
        title.clone(),
    )
    .await;
    check(Some("领航员"));
    request(
        reqwest::Method::DELETE,
        format!("grants/{grant}"),
        Value::Null,
    )
    .await;
    check(None);
    title["active"] = json!(false);
    request(reqwest::Method::PUT, format!("cosmetics/{item}"), title).await;
    post(ChatAction::Withdraw { id: msg });
    timeline(&bob, |s| {
        !s.pins.iter().any(|m| m.id == msg)
            && s.messages
                .iter()
                .any(|m| m.id == msg && m.content.is_none())
    });
    assert!(author.dispatch(Command::Logout) && reader.dispatch(Command::Logout));
    next(&alice, |u| matches!(u, Update::SignedOut));
    next(&bob, |u| matches!(u, Update::SignedOut));
    drop(owner_voice);
    admin.logout().await.unwrap();
}
