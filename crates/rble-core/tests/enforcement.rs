//! Run serially against the disposable loopback Compose stack only. This test
//! explicitly stops and resumes its local identity service to test lease expiry.
#![cfg(unix)]
use rble_core::{
    Client, Device, Error, ServerAddress, Session,
    voice::{Event, Voice},
};
use serde_json::{Value, json};
use std::{
    fs, io::Write, os::unix::fs::OpenOptionsExt, path::PathBuf, process::Command, time::Duration,
};
use tokio::time::timeout;
use zeroize::Zeroizing;

struct Lab {
    dir: PathBuf,
    client: Client,
    http: reqwest::Client,
    device: Device,
}
fn fresh() -> String {
    format!("{:032x}", rand::random::<u128>())
}
impl Lab {
    fn start() -> Self {
        let dir =
            PathBuf::from(std::env::var_os("RBLE_TEST_ROOT").expect("explicit loopback sandbox"));
        let ca = fs::read(dir.join("certificates/ca.pem")).unwrap();
        let client = Client::new(ServerAddress::new("127.0.0.1").unwrap(), Some(&ca)).unwrap();
        let http = reqwest::Client::builder()
            .https_only(true)
            .tls_built_in_root_certs(false)
            .add_root_certificate(reqwest::Certificate::from_pem(&ca).unwrap())
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let device = Device {
            platform: "windows".into(),
            device_id: "enforcement".into(),
            app_version: "0.1.0".into(),
            icon_pack_version: 1,
        };
        Self {
            dir,
            client,
            http,
            device,
        }
    }
    async fn owner(&self) -> Session {
        let bootstrap = self.dir.join("private/first-admin.invite");
        let secret_path = self.dir.join("private/test-owner.local");
        if bootstrap.exists() && !secret_path.exists() {
            let mut f = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&secret_path)
                .unwrap();
            f.write_all(fresh().as_bytes()).unwrap();
            f.sync_all().unwrap();
        }
        let secret = Zeroizing::new(fs::read_to_string(secret_path).unwrap());
        if bootstrap.exists() {
            let code = Zeroizing::new(fs::read_to_string(bootstrap).unwrap());
            self.client
                .register("local_test_owner", &secret, code.trim(), &self.device)
                .await
                .unwrap()
        } else {
            self.client
                .login("local_test_owner", &secret, &self.device)
                .await
                .unwrap()
        }
    }
    async fn member(&self) -> (Session, Zeroizing<String>) {
        let invite =
            Zeroizing::new(fs::read_to_string(self.dir.join("private/member.invite")).unwrap());
        let secret = Zeroizing::new(fresh());
        let name = format!("qa_{:010x}", rand::random::<u32>());
        let user = self
            .client
            .register(&name, &secret, invite.trim(), &self.device)
            .await
            .unwrap();
        (user, secret)
    }
    async fn post(&self, session: &Session, path: &str) -> Value {
        let url = format!("https://127.0.0.1:64739/api/v1/{path}");
        let response = self
            .http
            .post(url)
            .bearer_auth(session.credential())
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        response.json().await.unwrap()
    }
}
async fn await_channel(conn: &mut Voice, id: u32) {
    timeout(Duration::from_secs(4), async {
        while !conn.roster().current().is_some_and(|m| m.channel == id) {
            conn.next().await.unwrap();
        }
    })
    .await
    .expect("channel transition");
}
#[tokio::test]
#[ignore = "requires sandbox.ts up and fixtures"]
async fn acl_and_credential_replay() {
    let lab = Lab::start();
    let (me, _) = lab.member().await;
    let ticket = lab.post(&me, "voice/tickets").await;
    let pw = ticket["ticket"].as_str().unwrap();
    let mut v = Voice::connect(&lab.client, &me.user.username, pw)
        .await
        .unwrap();
    assert!(matches!(
        Voice::connect(&lab.client, &me.user.username, pw).await,
        Err(Error::Rejected(3))
    ));
    await_channel(&mut v, 0).await;
    assert!(v.roster().channels.contains_key(&101));
    assert!(v.roster().channels.contains_key(&102));
    let tx = v.sender();
    tx.join(101).await.unwrap();
    await_channel(&mut v, 101).await;
    tx.join(102).await.unwrap();
    timeout(Duration::from_secs(4), async {
        while !matches!(v.next().await.unwrap(), Event::Denied) {}
    })
    .await
    .expect("native channel ACL must deny Enter");
    assert_eq!(v.roster().current().unwrap().channel, 101);
    tx.join(0).await.unwrap();
    await_channel(&mut v, 0).await;
    me.logout().await.unwrap();
}

#[tokio::test]
#[ignore = "requires isolated native channel fixtures and the managed relay"]
async fn watch_handoff_checks_native_acl_before_replacing_live_phone() {
    let lab = Lab::start();
    let (phone, password) = lab.member().await;
    let watch = lab
        .client
        .login(
            &phone.user.username,
            &password,
            &Device {
                platform: "watchos".into(),
                device_id: "cellular-watch".into(),
                app_version: "0.2.0".into(),
                icon_pack_version: 0,
            },
        )
        .await
        .unwrap();
    let mut call = phone.voice().await.unwrap();
    await_channel(&mut call, 0).await;
    channel_ready(&phone, 0).await;
    let directory = watch.directory().await.unwrap();
    let request = async |channel: u32, takeover| {
        let room = directory.channels.iter().find(|r| r.id == channel).unwrap();
        lab.http
            .post("https://127.0.0.1:64739/api/v1/voice/tickets")
            .bearer_auth(watch.credential())
            .json(&json!({"instance":room.instance, "takeover": takeover}))
            .send()
            .await
            .unwrap()
    };
    assert_eq!(request(101, false).await.status(), 409);
    let join = async |channel| {
        let response = request(channel, true).await;
        assert_eq!(response.status(), 200);
        let grant: Value = response.json().await.unwrap();
        Voice::connect(
            &lab.client,
            &watch.user.username,
            grant["ticket"].as_str().unwrap(),
        )
        .await
    };
    assert!(matches!(join(102).await, Err(Error::Rejected(_))));
    // This is an actual round trip on the original call, not a cached roster.
    call.sender().mute(true, false).await.unwrap();
    timeout(Duration::from_secs(3), async {
        while !call.roster().current().unwrap().self_muted {
            call.next().await.unwrap();
        }
    })
    .await
    .unwrap();
    let handoff = join(101).await.unwrap();
    assert_eq!(handoff.roster().current().unwrap().channel, 101);
    timeout(Duration::from_secs(3), async {
        loop {
            match call.next().await {
                Ok(_) => continue,
                Err(Error::Revoked) => break,
                Err(_) => panic!("old device did not receive explicit revocation"),
            }
        }
    })
    .await
    .unwrap();
    phone.profile().await.unwrap();
    watch.logout().await.unwrap();
    phone.logout().await.unwrap();
}

#[tokio::test]
#[ignore = "requires disposable private test-admin registration"]
async fn voice_mute_reaches_the_relay_but_cannot_open_a_personal_mic() {
    let lab = Lab::start();
    let admin = lab.owner().await;
    let (member, _) = lab.member().await;
    let mut sender = member.voice().await.unwrap();
    let mut listener = admin.voice().await.unwrap();
    // The persistent test moderator may resume a different native room.
    let channel = sender.roster().current().unwrap().channel;
    listener.sender().join(channel).await.unwrap();
    await_channel(&mut listener, channel).await;
    let id = u64::try_from(member.user.id).unwrap();
    let session = sender.roster().session;
    let set = async |muted| {
        admin
            .administer(rble_core::admin::Operation::VoiceMute { id, muted })
            .await
            .unwrap();
    };
    let expect = async |voice: &mut Voice, muted: bool, personal: bool| {
        timeout(Duration::from_secs(5), async {
            while !voice
                .roster()
                .members
                .get(&session)
                .is_some_and(|user| user.muted == muted && user.self_muted == personal)
            {
                voice.next().await.unwrap();
            }
        })
        .await
        .expect("voice mute publication timed out");
    };
    let packet = async |receiver: &mut Voice| loop {
        if let Event::Audio { packet, .. } = receiver.next().await.unwrap()
            && packet.sender_session == session
        {
            break packet.frame_number;
        }
    };
    let tx = sender.sender();
    let send = |frame| assert!(tx.send_opus(frame, vec![0xf0, 0xff, 0xfe], false).unwrap());
    set(true).await;
    expect(&mut sender, true, false).await;
    expect(&mut listener, true, false).await;
    send(10);
    assert!(
        timeout(Duration::from_millis(220), packet(&mut listener))
            .await
            .is_err()
    );
    tx.mute(true, false).await.unwrap();
    expect(&mut sender, true, true).await;
    set(false).await;
    expect(&mut sender, false, true).await;
    expect(&mut listener, false, true).await;
    tx.mute(false, false).await.unwrap();
    expect(&mut sender, false, false).await;
    send(11);
    assert_eq!(
        timeout(Duration::from_secs(2), packet(&mut listener))
            .await
            .unwrap(),
        11
    );
    member.logout().await.unwrap();
    admin.logout().await.unwrap();
}

#[tokio::test]
#[ignore = "requires disposable private test-admin registration"]
async fn administrative_actions_revoke_live_devices_and_voice() {
    let lab = Lab::start();
    let admin = lab.owner().await;
    let (mut member, mut password) = lab.member().await;
    let id = member.user.id;
    let name = member.user.username.clone();
    let route = format!("admin/users/{id}");
    assert!(matches!(
        member.connection_history(admin.user.id).await,
        Err(Error::Api(403, _))
    ));
    assert!(!admin.connection_history(id).await.unwrap().is_empty());
    for action in ["disable", "reset", "signout"] {
        let mut events = member.events(None).await.unwrap();
        assert_eq!(events.next_event().await.unwrap()["type"], "ready");
        let mut voice = member.voice().await.unwrap();
        await_channel(&mut voice, 0).await;
        let reply = lab.post(&admin, &format!("{route}/{action}")).await;
        timeout(Duration::from_secs(4), async {
            tokio::join!(async { while voice.next().await.is_ok() {} }, async {
                while events.next_event().await.is_ok() {}
            });
        })
        .await
        .expect("forced disconnect timed out");
        assert!(matches!(member.profile().await, Err(Error::Revoked)));
        if action != "signout" {
            assert!(matches!(
                Voice::connect(&lab.client, &name, &password).await,
                Err(Error::Rejected(3))
            ));
            if action == "disable" {
                lab.post(&admin, &format!("{route}/enable")).await;
            } else {
                password = Zeroizing::new(fresh());
                let reset = reply["resetCode"].as_str().unwrap();
                lab.client.reset(reset, &password).await.unwrap();
                assert!(lab.client.reset(reset, &password).await.is_err());
            }
        }
        member = lab
            .client
            .login(&name, &password, &lab.device)
            .await
            .unwrap();
        assert_eq!(member.user.id, id);
    }
    member.logout().await.unwrap();
    admin.logout().await.unwrap();
}

fn sandbox_action(action: &str) -> bool {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    Command::new("bun")
        .current_dir(root)
        .args(["deploy/sandbox.ts", action])
        .output()
        .is_ok_and(|r| r.status.success())
}
struct Recovery;
impl Drop for Recovery {
    fn drop(&mut self) {
        let _ = sandbox_action("resume-auth");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "temporarily stops only the local identity service"]
async fn no_guest_fallback_during_service_failure() {
    let lab = Lab::start();
    let (member, _) = lab.member().await;
    let mut voice = member.voice().await.unwrap();
    await_channel(&mut voice, 0).await;
    let ini = Zeroizing::new(fs::read_to_string(lab.dir.join("voice/rble.ini")).unwrap());
    let guest = ini
        .lines()
        .find_map(|line| line.strip_prefix("serverpassword="))
        .unwrap();
    let recovery = Recovery;
    assert!(sandbox_action("pause-auth"));
    assert!(matches!(
        Voice::connect(&lab.client, "Unavailable", guest).await,
        Err(Error::Rejected(8))
    ));
    timeout(Duration::from_secs(12), async {
        while voice.next().await.is_ok() {}
    })
    .await
    .expect("voice lease remained valid without the registry");
    drop(recovery);
    let mut reconnected = member.voice().await.unwrap();
    await_channel(&mut reconnected, 0).await;
    assert_eq!(
        reconnected.roster().current().unwrap().user_id,
        Some(member.user.id as u32)
    );
    member.logout().await.unwrap();
}

async fn channel_ready(session: &Session, id: u32) -> rble_core::chat::Snapshot {
    timeout(Duration::from_secs(5), async {
        loop {
            match session.channel(id, None, None).await {
                Ok(view) => break view,
                Err(Error::Api(409, _)) => tokio::time::sleep(Duration::from_millis(35)).await,
                Err(e) => panic!("unexpected channel status {e}"),
            }
        }
    })
    .await
    .expect("no voice-bound channel")
}

#[tokio::test]
#[ignore = "requires an isolated voice directory with ACL fixtures"]
async fn channels_default_acl_messages_and_public_pins() {
    use futures_util::FutureExt;
    use rble_core::chat::{self, Card, Draft, Mode, Section};
    let lab = Lab::start();
    let admin = lab.owner().await;
    let directory = admin.admin_directory().await.unwrap();
    let key = |id| {
        directory
            .channels
            .iter()
            .find(|c| c.id == id)
            .unwrap()
            .instance
            .clone()
    };
    let lounge = key(101);
    let old = admin.channel_profile(&lounge).await.unwrap().profile;
    let original = directory.layout;
    let result = std::panic::AssertUnwindSafe(async {
        let (member, password) = lab.member().await;
        let home = member.community().await.unwrap();
        assert!(home.previews[&lounge].can_browse);
        assert!(!home.previews[&key(102)].can_browse);
        let mut layout = original.clone();
        layout.sections = vec![Section {
            title: "游戏区".into(),
            channels: vec![lounge.clone(), key(102)],
        }];
        layout.default_channel = Some(key(102));
        layout = admin.layout(&layout).await.unwrap();
        let mut allowed = member.voice().await.unwrap();
        await_channel(&mut allowed, 0).await;
        channel_ready(&member, 0).await;
        drop(allowed);
        layout.default_channel = Some(lounge.clone());
        admin.layout(&layout).await.unwrap();
        let mut next = old.clone();
        next.mode = Mode::Mixed;
        next.nickname = "队伍集结".into();
        next.announcement = "准备就绪".into();
        next.avatar = "🎮".into();
        next = admin
            .configure_channel(&lounge, &next)
            .await
            .unwrap()
            .profile;
        let mut v = member.voice().await.unwrap();
        let mut a = admin.voice().await.unwrap();
        await_channel(&mut v, 101).await;
        await_channel(&mut a, 101).await;
        let profile = channel_ready(&member, 101).await;
        assert_eq!(profile.channel.profile.announcement, "准备就绪");
        assert!(profile.access.send && !profile.access.pin);
        assert!(channel_ready(&admin, 101).await.access.pin);
        let list = member.directory().await.unwrap();
        assert_eq!(list.layout.sections[0].title, "游戏区");
        let mut events = admin.events(None).await.unwrap();
        assert_eq!(events.next_event().await.unwrap()["type"], "ready");
        let mut msg = chat::Send {
            nonce: chat::nonce(),
            reply_to: None,
            body: Draft {
                attachments: None,
                text: "**一起玩**".into(),
                card: Some(Card {
                    title: "开始组队".into(),
                    icon: "🔥".into(),
                    ..Default::default()
                }),
            },
        };
        assert!(matches!(
            member.send_message(101, &msg).await,
            Err(Error::Api(403, _))
        ));
        msg.body.card = None;
        let id = member.send_message(101, &msg).await.unwrap();
        timeout(Duration::from_secs(3), async {
            loop {
                let evt = events.next_event().await.unwrap();
                if evt["type"] == "message.sent" {
                    assert_eq!(evt["aggregate_id"], id);
                    assert!(!evt.to_string().contains("开始组队"));
                    break;
                }
            }
        })
        .await
        .unwrap();
        assert!(matches!(
            member.pin_message(101, id, true).await,
            Err(Error::Api(403, _))
        ));
        admin.pin_message(101, id, true).await.unwrap();
        assert_eq!(channel_ready(&member, 101).await.pins[0].id, id);
        let reply = chat::Send {
            nonce: chat::nonce(),
            body: Draft {
                attachments: None,
                text: "收到".into(),
                card: None,
            },
            reply_to: Some(id),
        };
        let reply_id = admin.send_message(101, &reply).await.unwrap();
        let read = channel_ready(&member, 101).await;
        let quote = read
            .messages
            .iter()
            .find(|m| m.id == reply_id)
            .unwrap()
            .quote
            .as_ref()
            .unwrap();
        assert_eq!(quote.summary.as_deref(), Some("一起玩"));
        v.sender().mute(true, false).await.unwrap();
        v.sender().join(0).await.unwrap();
        await_channel(&mut v, 0).await;
        assert!(v.roster().current().unwrap().self_muted);
        channel_ready(&member, 0).await;
        let target = chat::Destination {
            channel: 101,
            instance: lounge.clone(),
            topic: None,
        };
        assert!(member.channel(&target, None, None).await.is_ok());
        msg.nonce = chat::nonce();
        let cross = member.send_message(&target, &msg).await.unwrap();
        assert_eq!(v.roster().current().unwrap().channel, 0);
        admin.withdraw_message(101, cross).await.unwrap();
        admin.withdraw_message(101, id).await.unwrap();
        admin.withdraw_message(101, reply_id).await.unwrap();
        next.mode = Mode::VoiceOnly;
        admin.configure_channel(&lounge, &next).await.unwrap();
        assert!(channel_ready(&admin, 101).await.messages.is_empty());
        assert!(matches!(
            admin.send_message(101, &msg).await,
            Err(Error::Api(409, _))
        ));
        let mut other_device = lab.device.clone();
        other_device.device_id = "second_install".into();
        let second = lab
            .client
            .login(&member.user.username, &password, &other_device)
            .await
            .unwrap();
        let mut other = second.voice().await.unwrap();
        await_channel(&mut other, 101).await;
        channel_ready(&second, 101).await;
        timeout(Duration::from_secs(4), async {
            while v.next().await.is_ok() {}
        })
        .await
        .expect("previous voice connection still present");
        assert!(member.channel(0, None, None).await.is_ok());
        assert!(member.profile().await.is_ok());
        member.logout().await.unwrap();
        second.logout().await.unwrap();
    })
    .catch_unwind()
    .await;
    // Restore both presentation and join policy even on a test assertion.
    let mut restore = old;
    restore.revision = admin
        .channel_profile(&lounge)
        .await
        .unwrap()
        .profile
        .revision;
    admin.configure_channel(&lounge, &restore).await.unwrap();
    let mut layout = original;
    layout.revision = admin.admin_directory().await.unwrap().layout.revision;
    admin.layout(&layout).await.unwrap();
    admin.logout().await.unwrap();
    if let Err(e) = result {
        std::panic::resume_unwind(e)
    }
}

#[tokio::test]
#[ignore = "creates and retires an empty fixture under the local voice root"]
async fn managed_channel_lifecycle_is_acknowledged_by_the_native_server() {
    use rble_core::chat::{ChannelJob, JobState};
    let lab = Lab::start();
    let admin = lab.owner().await;
    let (member, _) = lab.member().await;
    let mut link = member.voice().await.unwrap();
    await_channel(&mut link, 0).await;
    let settle = async |mut job: ChannelJob| {
        timeout(Duration::from_secs(15), async {
            while job.state == JobState::Pending {
                tokio::time::sleep(Duration::from_millis(300)).await;
                job = admin.channel_job(job.id).await.unwrap();
            }
            assert!(job.state == JobState::Applied);
        })
        .await
        .expect("no voice bridge acknowledgement");
    };
    let name = format!("QA{:08x}", rand::random::<u32>());
    assert!(matches!(
        member.create_channel(&name).await,
        Err(Error::Api(403, _))
    ));
    let create = admin.create_channel(&name).await.unwrap();
    let key = create.instance.clone();
    settle(create).await;
    let channel = admin.channel_profile(&key).await.unwrap();
    timeout(Duration::from_secs(3), async {
        while !link.roster().channels.contains_key(&channel.id) {
            link.next().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert_eq!(link.roster().channels[&channel.id].name, name);
    link.sender().join(channel.id).await.unwrap();
    await_channel(&mut link, channel.id).await;
    channel_ready(&member, channel.id).await;
    assert!(matches!(
        admin.archive_channel(&key).await,
        Err(Error::Api(409, _))
    ));
    link.sender().join(0).await.unwrap();
    await_channel(&mut link, 0).await;
    channel_ready(&member, 0).await;
    settle(admin.archive_channel(&key).await.unwrap()).await;
    timeout(Duration::from_secs(3), async {
        while link.roster().channels.contains_key(&channel.id) {
            link.next().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert!(matches!(
        admin.channel_profile(&key).await,
        Err(Error::Api(404, _))
    ));
    member.logout().await.unwrap();
    admin.logout().await.unwrap();
}

#[cfg(feature = "audio")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "changes only the isolated sandbox voice rate and restores it"]
async fn live_bandwidth_changes_keep_the_same_voice_session() {
    use rble_core::audio::mixer::{Microphone, RATE, TICK};
    use tokio::time::{MissedTickBehavior, interval, sleep};
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = sandbox_action("test-bandwidth-restore");
        }
    }
    let lab = Lab::start();
    let (speaker, _) = lab.member().await;
    let (listener, _) = lab.member().await;
    let (mut a, mut b) = (
        speaker.voice().await.unwrap(),
        listener.voice().await.unwrap(),
    );
    timeout(Duration::from_secs(4), async {
        while !a.roster().udp || a.roster().members.len() < 2 {
            a.next().await.unwrap();
        }
        while !b.roster().udp || b.roster().members.len() < 2 {
            b.next().await.unwrap();
        }
    })
    .await
    .unwrap();
    let tx = a.sender();
    let rx = b.sender();
    let session = a.roster().session;
    let _restore = Restore;
    let mut seq = 1;
    for (action, bps, ticks, frames) in [
        ("", 558000, 1, 400),
        ("test-bandwidth-24000", 24000, 4, 20),
        ("test-bandwidth-invalid", 24000, 4, 10),
        ("test-bandwidth-48000", 48000, 2, 20),
        // Cross the 360-packet accounting window again after the reset.
        ("test-bandwidth-restore", 558000, 1, 400),
    ] {
        if !action.is_empty() {
            assert!(sandbox_action(action));
            if action.ends_with("invalid") {
                sleep(Duration::from_millis(200)).await;
            }
            timeout(Duration::from_secs(2), async {
                while (tx.max_bandwidth(), rx.max_bandwidth()) != (bps, bps) {
                    sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("rate was not applied atomically to both clients");
        }
        assert_eq!(tx.max_bandwidth(), bps);
        let mut mic = Microphone::with_bandwidth(bps).unwrap();
        assert_eq!(mic.packet_ticks() as usize, ticks);
        let mut timer = interval(Duration::from_millis(10 * ticks as u64));
        timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let first = seq;
        let mut received = std::collections::BTreeSet::new();
        let mut sent = 0;
        let budget = sleep(Duration::from_millis(10 * (ticks * frames) as u64 + 300));
        tokio::pin!(budget);
        loop {
            tokio::select! {
                _=&mut budget=>break,
                _=timer.tick(), if sent<frames=>{
                    for _ in 0..ticks{
                        let mut pcm=std::array::from_fn(|i| (i as f32 *0.06545).sin()*0.2);
                        if let Some(packet)=mic.encode(&mut pcm,true).unwrap(){
                            assert!(tx.send_opus(seq,packet,false).unwrap());
                            sent+=1;
                        }
                    }
                    seq+=ticks as u64;
                },
                reply=b.next()=>{
                    if let Event::Audio{packet,via_udp}=reply.unwrap()
                        && packet.sender_session==session && packet.frame_number>=first {
                        assert!(via_udp);
                        assert_eq!(opus::packet::get_nb_samples(&packet.opus_data,RATE).unwrap(),TICK*ticks);
                        received.insert(packet.frame_number);
                        if received.len()==frames {break;}
                    }
                }
            }
        }
        eprintln!(
            "limit {bps}, {} ms, received {}/{frames}",
            ticks * 10,
            received.len()
        );
        assert_eq!(sent, frames);
        assert!(received.contains(&first), "lost speech onset at new rate");
        assert!(received.len() * 100 >= frames * 99);
    }
    speaker.logout().await.unwrap();
    listener.logout().await.unwrap();
}
