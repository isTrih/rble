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

async fn relay(sender: &Voice, listener: &mut Voice, start: u64) {
    let tx = sender.sender();
    let origin = sender.roster().session;
    let mut ticker = tokio::time::interval(Duration::from_millis(10));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // Socket-to-socket timings only, excluding audio capture/playout. Keep
    // app scheduling delays separate from transport and receiver buffering.
    let mut relay_us = Vec::with_capacity(100);
    let mut max_queue = 0;
    let mut max_schedule = 0;
    for frame in start + 1..=start + 100 {
        let scheduled = ticker.tick().await;
        max_schedule = max_schedule.max(scheduled.elapsed().as_micros());
        let sent = std::time::Instant::now();
        assert!(
            tx.send_opus(frame, vec![0xf0, 0xff, 0xfe], frame == start + 100)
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

/// An optional longer ABBA trial. Exercise the actual encoder and software
/// mixer, without reading a microphone or playing test audio on the host.
/// Transmission never waits for the previous frame to arrive.
#[cfg(feature = "audio")]
async fn paced_audio(sender: &Voice, listener: &mut Voice, start: u64, loaded: bool) {
    use rble_core::audio::mixer::{FRAME, Microphone, Mixer};
    use std::time::Instant;
    const N: usize = 600;
    let origin = sender.roster().session;
    let tx = sender.sender();
    let mut microphone = Microphone::with_bandwidth(tx.max_bandwidth()).unwrap();
    assert_eq!(microphone.packet_ticks(), 1);
    let mut mixer = Mixer::default();
    let mut sent = vec![None::<Instant>; N];
    let mut arrivals = Vec::with_capacity(N);
    let mut queue = Vec::with_capacity(N);
    let mut late = Vec::with_capacity(N);
    let mut encoding = Vec::with_capacity(N);
    let mut delay = Vec::with_capacity(N);
    let mut clock = tokio::time::interval(Duration::from_millis(10));
    clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut i = 0;
    while i < N + 18 {
        tokio::select! {biased;
            input=listener.next_timed()=>{
                let (at,event)=input.unwrap();
                if let Event::Audio{packet,via_udp}=event && packet.sender_session==origin{
                    assert!(via_udp);
                    let slot=(packet.frame_number-start-1) as usize;
                    arrivals.push(at.duration_since(sent[slot].unwrap()).as_micros());
                    queue.push(at.elapsed().as_micros());
                    mixer.push(packet);
                }
            }
            target=clock.tick()=>{
                if i<N{
                    late.push(target.elapsed().as_micros());
                    let mut pcm=std::array::from_fn(|k|{
                        let t=(i*FRAME+k)as f32*std::f32::consts::TAU/48000.;
                        ((227.*t).sin()+0.45*(322.*t).cos())*0.18
                    });
                    let encode=Instant::now();
                    let data=microphone.encode(&mut pcm,true).unwrap().unwrap();
                    encoding.push(encode.elapsed().as_micros());
                    sent[i]=Some(Instant::now());
                    assert!(tx.send_opus(start+i as u64+1,data,i==N-1).unwrap());
                }
                let samples=mixer.mix_observed(|_,seq,_|{
                    delay.push(sent[(seq-start-1)as usize].unwrap().elapsed().as_micros())
                });
                assert!(samples.iter().all(|v|v.is_finite()));
                i+=1;
            }
        }
    }
    let percentile = |list: &mut [u128], p: usize| {
        list.sort_unstable();
        list[(list.len() * p).div_ceil(100) - 1]
    };
    let totals = mixer.totals();
    println!(
        "VOICE load={} frames={} relay_p50_us={} relay_p95_us={} relay_p99_us={} queue_p99_us={} schedule_p99_us={} encode_p99_us={} mix_p95_us={} received={} concealed={} fallbacks={} send_drops={} receive_drops={}",
        u8::from(loaded),
        arrivals.len(),
        percentile(&mut arrivals, 50),
        percentile(&mut arrivals, 95),
        percentile(&mut arrivals, 99),
        percentile(&mut queue, 99),
        percentile(&mut late, 99),
        percentile(&mut encoding, 99),
        percentile(&mut delay, 95),
        totals.received,
        totals.concealed,
        sender.quality().udp_fallbacks + listener.quality().udp_fallbacks,
        sender.quality().local_send_drops,
        listener.quality().local_receive_drops
    );
    assert_eq!(arrivals.len(), N);
    assert_eq!(
        sender.quality().udp_fallbacks + listener.quality().udp_fallbacks,
        0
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
    use rble_core::files::{Phase, Transfer};
    let spectator = client
        .register(
            "file_reader",
            &chat::nonce(),
            invite.trim(),
            &Device::native("direct-external".into()),
        )
        .await
        .unwrap();
    let directory = owner.files(None, None).await.unwrap();
    let folder = directory
        .folders
        .iter()
        .find(|d| d.channel == 0)
        .expect("root folder");
    assert!(folder.can_upload);
    let key = &folder.instance;
    let original = root.join("test-file");
    let mut bytes = vec![0u8; (2 << 20) + 73];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = (i % 239) as u8
    }
    fs::write(&original, &bytes).unwrap();
    let (updates, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let task = Transfer::new(move |p| {
        let _ = updates.send(p);
    });
    let paused = owner.prioritize_voice();
    let (media, _) = tokio::join!(
        owner.upload_file(key, "任意文件.exe", &original, &task),
        async {
            assert_eq!(rx.recv().await.unwrap().phase, Phase::Paused);
            assert_eq!(owner.media_usage().await.unwrap().reserved_bytes, 0);
            drop(paused);
            while rx.recv().await.unwrap().done == 0 {}
            let call = owner.prioritize_voice();
            while rx.recv().await.unwrap().phase != Phase::Paused {}
            assert_eq!(owner.media_usage().await.unwrap().reserved_bytes, 0);
            drop(call);
        }
    );
    let media = media.unwrap();
    assert!(media.objects[0].key.starts_with("private/"));
    let reuse = owner
        .upload_file(key, "任意文件.exe", &original, &task)
        .await
        .unwrap();
    assert_eq!(media.id, reuse.id);
    let list = reader.files(Some(key), None).await.unwrap();
    assert!(!list.current.unwrap().can_upload);
    assert_eq!(list.files.len(), 1);
    let file = list.files[0].clone();
    assert!(reader.media(media.id).await.is_err());
    assert!(reader.delete_file(file.id).await.is_err());
    let out = root.join("saved");
    let (updates, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let t = Transfer::new(move |p| {
        let _ = updates.send(p);
    });
    let reader_copy = reader.clone();
    let download = tokio::spawn({
        let (file, path) = (file.clone(), out.clone());
        async move { reader_copy.download_file(&file, path, &t).await }
    });
    while rx.recv().await.unwrap().done < 1 << 20 {}
    let mut listening = reader.voice().await.unwrap();
    let first = timeout(Duration::from_secs(2), async {
        loop {
            let p = rx.recv().await.unwrap();
            if p.phase == Phase::Paused {
                break p.done;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(first, 1 << 20);
    assert!(!out.exists());
    let mut sending = owner.voice().await.unwrap();
    let channel = joined(&owner, &mut sending, 0).await.channel;
    joined(&reader, &mut listening, 0).await;
    let session = sending.roster().session;
    let base = reader.media_usage().await.unwrap().public_base_url.unwrap();
    let cache = PreviewStore::new(&root, &reader, &base).unwrap();
    relay(&sending, &mut listening, 0).await;
    assert!(rx.try_recv().is_err());
    let other = root.join("another");
    let external = Transfer::default();
    let (_, ok) = tokio::join!(
        relay(&sending, &mut listening, 100),
        spectator.download_file(&file, other.clone(), &external)
    );
    ok.unwrap();
    assert!(fs::read(&other).unwrap() == bytes);
    assert!(!out.exists() && rx.try_recv().is_err());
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
        assert!(
            avatar
                .objects
                .iter()
                .chain(&photo.objects)
                .all(|o| o.metadata.mime == "image/webp")
        );
        let repeated = owner
            .upload_picture(root.join("photo.png"), Some(channel.instance.clone()))
            .await
            .unwrap();
        assert_eq!(repeated.id, photo.id);
        let video = owner
            .upload_clip(root.join("sample.mp4"), channel.instance.clone(), None)
            .await
            .unwrap();
        assert_eq!(video.objects[0].metadata.mime, "video/mp4");
        assert_eq!(video.objects[1].metadata.mime, "image/webp");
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
        let progress = Transfer::default();
        let opened = cache.open(&reader, video.id, &progress).await.unwrap();
        assert!(opened.video && opened.path.extension().unwrap() == "mp4");
        let movie = opened.path.clone();
        assert!(movie.is_file());
        drop(opened);
        assert!(!movie.exists());
        let picture = cache.open(&reader, photo.id, &progress).await.unwrap();
        assert!(!picture.video);
        assert_eq!(image::image_dimensions(&picture.path).unwrap(), (800, 450));
        (id, photo.id, video.id)
    };
    let (_, (id, photo, video)) = tokio::join!(relay(&sending, &mut listening, 200), transfer);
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
    assert!(
        cache
            .open(&reader, video, &Transfer::default())
            .await
            .is_err()
    );
    drop(sending);
    drop(listening);
    download.await.unwrap().unwrap();
    assert!(fs::read(&out).unwrap() == bytes);
    assert!(
        rx.try_recv()
            .is_ok_and(|p| p.done == first && p.phase == Phase::Transferring)
    );
    // No auto-open, partial file or replacement even on an existing path.
    let cancelled = Transfer::default();
    let guard = reader.prioritize_voice();
    let (result, _) = tokio::join!(
        reader.download_file(&file, root.join("cancelled"), &cancelled),
        async {
            tokio::task::yield_now().await;
            cancelled.cancel()
        }
    );
    drop(guard);
    assert!(result.is_err() && !root.join("cancelled").exists());
    #[cfg(feature = "audio")]
    if std::env::var_os("RBLE_MEDIA_STRESS").is_some() {
        let mut sending = owner.voice().await.unwrap();
        let mut listening = reader.voice().await.unwrap();
        joined(&owner, &mut sending, 0).await;
        joined(&reader, &mut listening, 0).await;
        for (index, loaded) in [false, true, true, false].into_iter().enumerate() {
            let task = Transfer::default();
            let stress = loaded.then(|| {
                let session = spectator.clone();
                let file = file.clone();
                let task = task.clone();
                let path = root.join("overlap");
                tokio::task::spawn_blocking(move || {
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .unwrap()
                        .block_on(async {
                            let mut complete = 0;
                            while !task.is_cancelled() {
                                match session.download_file(&file, path.clone(), &task).await {
                                    Ok(()) => {
                                        tokio::fs::remove_file(&path).await.unwrap();
                                        complete += 1;
                                    }
                                    Err(_) if task.is_cancelled() => break,
                                    Err(Error::Api(code, _)) => {
                                        panic!("load transfer HTTP {code} after {complete} files")
                                    }
                                    Err(_) => panic!("load transfer failed"),
                                }
                            }
                            complete
                        })
                })
            });
            // The disposable relay's independently sampled NIC counter can
            // now be correlated to this six-second one-speaker interval.
            let phase = root.join("voice/qos-phase");
            fs::write(&phase, index.to_string()).unwrap();
            paced_audio(&sending, &mut listening, index as u64 * 800, loaded).await;
            fs::remove_file(phase).unwrap();
            task.cancel();
            if let Some(worker) = stress {
                assert!(worker.await.unwrap() > 0)
            }
            // Require an actual client Ping, native lease and directory read.
            // Wait two rounds for the first ping exchange and IPC refresh.
            if index >= 1 {
                let directory = reader.community().await.unwrap();
                let speaker = directory.previews[&channel.instance]
                    .members
                    .iter()
                    .find(|u| u.id == owner.user.id)
                    .unwrap();
                let stats = speaker.quality.expect("missing voice RTT").stats;
                assert!(stats.transport == chat::VoiceTransport::Udp);
                assert!(stats.loss_per_mille.is_some());
                assert!(stats.late_per_mille.is_some());
            }
        }
    }
    // Private media stays off the public CDN. Re-opening a cached thumbnail
    // requires a live readable reference even after a successful download.
    let peer = owner.direct(reader.user.id).await.unwrap();
    let private = chat::Destination {
        channel: peer.room.id,
        instance: peer.room.instance,
        topic: None,
    };
    let photo = owner
        .upload_picture(root.join("photo.png"), Some(private.instance.clone()))
        .await
        .unwrap();
    assert!(photo.objects.iter().all(|p| p.key.starts_with("private/")));
    assert!(reader.media(photo.id).await.is_err());
    let draft = Send {
        nonce: chat::nonce(),
        reply_to: None,
        body: Draft {
            attachments: Some(vec![Attachment::Image {
                upload_id: photo.id,
            }]),
            ..Default::default()
        },
    };
    let msg = owner.send_message(private.clone(), &draft).await.unwrap();
    assert!(spectator.media(photo.id).await.is_err());
    let thumb = cache
        .preview(&reader, Preview::Image(photo.id))
        .await
        .unwrap();
    assert_eq!(image::image_dimensions(thumb).unwrap(), (480, 270));
    let view = cache
        .open(&reader, photo.id, &Transfer::default())
        .await
        .unwrap();
    assert_eq!(image::image_dimensions(&view.path).unwrap(), (800, 450));
    owner.withdraw_message(private, msg).await.unwrap();
    assert!(
        cache
            .preview(&reader, Preview::Image(photo.id))
            .await
            .is_err()
    );
    assert!(
        cache
            .open(&reader, photo.id, &Transfer::default())
            .await
            .is_err()
    );
    owner.delete_file(file.id).await.unwrap();
    assert!(
        reader
            .download_file(&file, root.join("removed"), &Transfer::default())
            .await
            .is_err()
    );
    assert!(!root.join("removed").exists());
    spectator.logout().await.unwrap();
    owner.logout().await.unwrap();
    reader.logout().await.unwrap();
}
