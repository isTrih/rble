//! Against a dedicated loopback registry + real S3 store only.
use rble_core::{
    Client, Device, ServerAddress,
    upload::{Encoded, Purpose},
};
use std::{fs, path::PathBuf};

#[tokio::test]
#[ignore = "requires a fresh isolated TLS registry with direct uploads enabled"]
async fn direct_avatar_and_thumbnail() {
    let root = PathBuf::from(std::env::var_os("RBLE_MEDIA_TEST_ROOT").expect("test root"));
    let ca = fs::read(root.join("certificates/ca.pem")).unwrap();
    let client = Client::new(ServerAddress::new("127.0.0.1").unwrap(), Some(&ca)).unwrap();
    let password = fs::read_to_string(root.join("private/test-owner.local")).unwrap();
    let invite = fs::read_to_string(root.join("private/first-admin.invite")).unwrap();
    let owner = client
        .register(
            "local_test_owner",
            password.trim(),
            invite.trim(),
            &Device::native("direct-test".into()),
        )
        .await
        .unwrap();
    assert!(owner.media_usage().await.unwrap().enabled);
    let file = |name: &str| Encoded {
        path: root.join(name),
        mime: "image/png".into(),
        width: 1,
        height: 1,
        duration_ms: 0,
    };
    let avatar = owner
        .upload(Purpose::Avatar, None, file("tiny.png"), None)
        .await
        .unwrap();
    let profile = owner.select_avatar(Some(avatar.id)).await.unwrap();
    let asset = owner.asset(profile.avatar_asset_id.unwrap()).await.unwrap();
    assert_eq!(asset.asset["static_key"], avatar.objects[0].key);
    let image = owner
        .upload(
            Purpose::Image,
            None,
            file("tiny.png"),
            Some(file("tiny.png")),
        )
        .await
        .unwrap();
    assert_eq!(image.objects[1].kind, "thumbnail");
    assert_eq!(
        owner.confirm_upload(image.id).await.unwrap().objects[0].key,
        image.objects[0].key
    );
    let usage = owner.media_usage().await.unwrap();
    assert_eq!(usage.reserved_bytes, 0);
    assert_eq!(
        usage.used_bytes,
        3 * fs::metadata(root.join("tiny.png")).unwrap().len()
    );
    owner.logout().await.unwrap();
}

use rble_core::{
    Error, Session,
    chat::{self, Attachment, Draft, Send},
    pictures::{Preview, PreviewStore},
    voice::{Event, Voice},
};
use std::time::Duration;
use tokio::time::{sleep, timeout};

async fn joined(session: &Session, voice: &mut Voice, channel: u32) -> chat::Snapshot {
    timeout(Duration::from_secs(8), async {
        while !voice.roster().udp
            || !voice
                .roster()
                .current()
                .is_some_and(|m| m.channel == channel)
        {
            voice.next().await.unwrap();
        }
        loop {
            match session.channel(channel, None, None).await {
                Ok(view) => break view,
                Err(Error::Api(409, _)) => sleep(Duration::from_millis(50)).await,
                Err(_) => panic!("unexpected channel status"),
            }
        }
    })
    .await
    .expect("voice-bound channel")
}

async fn relay(sender: &Voice, listener: &mut Voice) {
    let tx = sender.sender();
    let origin = sender.roster().session;
    let mut ticker = tokio::time::interval(Duration::from_millis(10));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // Socket-to-socket timings only, excluding audio capture/playout. Keep
    // app scheduling delays separate from transport and receiver buffering.
    let mut relay_us = Vec::with_capacity(100);
    let mut max_queue = 0;
    let mut max_schedule = 0;
    for frame in 1..=100 {
        let scheduled = ticker.tick().await;
        max_schedule = max_schedule.max(scheduled.elapsed().as_micros());
        let sent = std::time::Instant::now();
        assert!(
            tx.send_opus(frame, vec![0xf0, 0xff, 0xfe], frame == 100)
                .unwrap()
        );
        timeout(Duration::from_millis(400), async {
            loop {
                let (received, event) = listener.next_timed().await.unwrap();
                if let Event::Audio { packet, via_udp } = event
                    && packet.sender_session == origin
                {
                    assert!(via_udp);
                    assert_eq!(packet.frame_number, frame);
                    relay_us.push(received.duration_since(sent).as_micros());
                    max_queue = max_queue.max(received.elapsed().as_micros());
                    break;
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("UDP timeout frame={frame} send_drops={} receive_drops={} schedule_us={max_schedule} queue_us={max_queue}",
            sender.quality().local_send_drops,listener.quality().local_receive_drops));
    }
    relay_us.sort_unstable();
    println!(
        "UDP loopback frames=100 p50_us={} p95_us={} max_us={} queue_us={max_queue} schedule_us={max_schedule}",
        relay_us[49], relay_us[94], relay_us[99]
    );
}

#[tokio::test]
#[ignore = "requires deploy/verify-media.ts --voice with a private loopback bucket"]
async fn voice_attachments() {
    let root = PathBuf::from(std::env::var_os("RBLE_MEDIA_TEST_ROOT").expect("test root"));
    let ca = fs::read(root.join("certificates/ca.pem")).unwrap();
    let client = Client::new(ServerAddress::new("127.0.0.1").unwrap(), Some(&ca)).unwrap();
    let password = fs::read_to_string(root.join("private/test-owner.local")).unwrap();
    let invite = fs::read_to_string(root.join("private/member.invite")).unwrap();
    let owner = client
        .login(
            "local_test_owner",
            password.trim(),
            &Device::native("direct-owner".into()),
        )
        .await
        .unwrap();
    let reader = client
        .register(
            "media_reader",
            &chat::nonce(),
            invite.trim(),
            &Device::native("direct-reader".into()),
        )
        .await
        .unwrap();
    let mut sending = owner.voice().await.unwrap();
    let mut listening = reader.voice().await.unwrap();
    let channel = joined(&owner, &mut sending, 0).await.channel;
    joined(&reader, &mut listening, 0).await;
    let session = sending.roster().session;
    let base = reader.media_usage().await.unwrap().public_base_url.unwrap();
    let cache = PreviewStore::new(&root, &reader, &base).unwrap();
    let transfer = async {
        let avatar = owner
            .upload_picture(root.join("photo.png"), None)
            .await
            .unwrap();
        let face = owner
            .select_avatar(Some(avatar.id))
            .await
            .unwrap()
            .avatar_asset_id
            .unwrap();
        let path = cache.preview(&reader, Preview::Avatar(face)).await.unwrap();
        assert_eq!(image::image_dimensions(path).unwrap(), (160, 160));
        let photo = owner
            .upload_picture(root.join("photo.png"), Some(channel.instance.clone()))
            .await
            .unwrap();
        let video = owner
            .upload_clip(root.join("sample.mp4"), channel.instance.clone(), None)
            .await
            .unwrap();
        assert!(matches!(
            reader.media(photo.id).await,
            Err(Error::Api(404, _))
        ));
        let attachments = vec![
            Attachment::Image {
                upload_id: photo.id,
            },
            Attachment::Video {
                upload_id: video.id,
            },
            Attachment::ExternalVideo {
                url: "https://outside.invalid/movie".into(),
            },
        ];
        let id = owner
            .send_message(
                0,
                &Send {
                    nonce: chat::nonce(),
                    reply_to: None,
                    body: Draft {
                        attachments: Some(attachments.clone()),
                        ..Default::default()
                    },
                },
            )
            .await
            .unwrap();
        owner
            .edit_message(
                0,
                id,
                &Draft {
                    text: "更新说明".into(),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let view = reader.channel(0, None, None).await.unwrap();
        let post = view.messages.iter().find(|m| m.id == id).unwrap();
        assert!(post.content.as_ref().unwrap().attachments == attachments);
        let preview = cache
            .preview(&reader, Preview::Image(photo.id))
            .await
            .unwrap();
        assert_eq!(image::image_dimensions(&preview).unwrap(), (480, 270));
        assert_eq!(
            cache
                .preview(&reader, Preview::Image(photo.id))
                .await
                .unwrap(),
            preview
        );
        let poster = cache
            .preview(&reader, Preview::Video(video.id))
            .await
            .unwrap();
        assert_eq!(image::image_dimensions(poster).unwrap(), (640, 360));
        assert!(
            cache
                .open_url(&reader, video.id)
                .await
                .unwrap()
                .path()
                .ends_with("/primary")
        );
        (id, photo.id, video.id)
    };
    let (_, (id, photo, video)) = tokio::join!(relay(&sending, &mut listening), transfer);
    assert_eq!(sending.roster().session, session);
    assert_eq!(sending.quality().local_send_drops, 0);
    assert_eq!(sending.quality().udp_fallbacks, 0);
    assert_eq!(listening.quality().local_receive_drops, 0);
    listening.sender().join(101).await.unwrap();
    joined(&reader, &mut listening, 101).await;
    assert!(cache.preview(&reader, Preview::Image(photo)).await.is_ok());
    listening.sender().join(0).await.unwrap();
    joined(&reader, &mut listening, 0).await;
    assert!(cache.preview(&reader, Preview::Image(photo)).await.is_ok());
    owner.withdraw_message(0, id).await.unwrap();
    assert!(cache.preview(&reader, Preview::Image(photo)).await.is_err());
    assert!(cache.open_url(&reader, video).await.is_err());
    drop(sending);
    drop(listening);
    owner.logout().await.unwrap();
    reader.logout().await.unwrap();
}
