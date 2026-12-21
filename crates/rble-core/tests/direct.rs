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
use std::time::{Duration, Instant};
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

async fn report_udp_health(
    sender: &Voice,
    listener: &mut Voice,
    mut late: impl FnMut(u64, Instant),
) {
    // The trial has already failed. Keep draining while waiting for the
    // next heartbeat, so a late delivery is distinguishable from no delivery.
    // Neither the playout statistics nor the pass criterion include this time.
    let origin = sender.roster().session;
    let _ = timeout(Duration::from_millis(4500), async {
        while let Ok((at, event)) = listener.next_timed().await {
            if let Event::Audio {
                packet,
                via_udp: true,
            } = event
                && packet.sender_session == origin
            {
                late(packet.frame_number, at);
            }
        }
    })
    .await;
    let (tx, rx) = (sender.quality(), listener.quality());
    eprintln!(
        "UDP health sent_good={} sent_lost={} sent_late={} io_errors={} rejected={} fallbacks={}",
        tx.uplink_good,
        tx.uplink_lost,
        tx.uplink_late,
        tx.udp_io_errors + rx.udp_io_errors,
        rx.udp_rejected,
        tx.udp_fallbacks + rx.udp_fallbacks
    );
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
        let result = timeout(Duration::from_millis(400), async {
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
        .await;
        if result.is_err() {
            let mut delivered_late = false;
            report_udp_health(sender, listener, |n, _| delivered_late |= n == frame).await;
            let (tx, rx) = (sender.quality(), listener.quality());
            panic!(
                "UDP timeout frame={frame} delivered_late={} send_drops={} receive_drops={} schedule_us={max_schedule} queue_us={max_queue}",
                u8::from(delivered_late),
                tx.local_send_drops,
                rx.local_receive_drops
            );
        }
    }
    relay_us.sort_unstable();
    println!(
        "UDP loopback frames=100 p50_us={} p95_us={} max_us={} queue_us={max_queue} schedule_us={max_schedule}",
        relay_us[50], relay_us[95], relay_us[99]
    );
}

// Count distinct sequence numbers. Neither a duplicate nor a datagram
// from a different trial can fill a missing slot or replace its timestamp.
#[cfg(feature = "audio")]
struct Receipts {
    first: u64,
    at: Vec<Option<Instant>>,
    duplicates: usize,
    outside: usize,
}

#[cfg(feature = "audio")]
impl Receipts {
    fn new(first: u64, count: usize) -> Self {
        Self {
            first,
            at: vec![None; count],
            duplicates: 0,
            outside: 0,
        }
    }

    fn record(&mut self, frame: u64, at: Instant) -> Option<usize> {
        let Some(i) = frame
            .checked_sub(self.first)
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&i| i < self.at.len())
        else {
            self.outside += 1;
            return None;
        };
        if self.at[i].is_some() {
            self.duplicates += 1;
            return None;
        }
        self.at[i] = Some(at);
        Some(i)
    }

    fn missing(&self) -> usize {
        self.at.iter().filter(|at| at.is_none()).count()
    }
}

#[cfg(feature = "audio")]
#[test]
fn a_repeated_or_late_datagram_never_repairs_the_test_window() {
    let mut log = Receipts::new(801, 3);
    let now = Instant::now();
    let later = now + Duration::from_secs(1);
    assert_eq!(log.record(803, now), Some(2));
    assert_eq!(log.record(801, now), Some(0));
    assert_eq!(log.record(801, later), None);
    assert_eq!(log.at[0], Some(now));
    assert_eq!(log.record(800, later), None);
    assert_eq!(log.record(u64::MAX, later), None);
    assert_eq!((log.duplicates, log.outside), (1, 2));
    let missed_deadline = log.missing();
    assert_eq!(log.record(802, later), Some(1));
    assert_eq!((missed_deadline, log.missing()), (1, 0));
}

/// An optional longer ABBA trial. Exercise the actual encoder and software
/// mixer, without reading a microphone or playing test audio on the host.
/// Transmission never waits for the previous frame to arrive.
#[cfg(feature = "audio")]
async fn paced_audio(sender: &Voice, listener: &mut Voice, start: u64, loaded: bool) {
    use rble_core::audio::mixer::{FRAME, Microphone, Mixer};
    const N: usize = 600;
    let origin = sender.roster().session;
    let tx = sender.sender();
    let mut microphone = Microphone::with_bandwidth(tx.max_bandwidth()).unwrap();
    assert_eq!(microphone.packet_ticks(), 1);
    let mut mixer = Mixer::default();
    let mut sent = vec![None::<Instant>; N];
    let mut receipts = Receipts::new(start + 1, N);
    let mut gaps = Vec::new();
    let mut delivered = Vec::with_capacity(N);
    let mut deadlines = Vec::with_capacity(N + 18);
    let mut next = 0;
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
                    let Some(slot)=receipts.record(packet.frame_number,at) else {continue};
                    delivered.push((Instant::now(),packet.clone()));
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
                // Keep the synthetic 10 ms deadline strict. The real device
                // driver may have up to 2.5 ms of hardware headroom.
                let before=mixer.totals().concealed;
                let due=Instant::now();
                deadlines.push((due,delivered.len()));
                let expected=next;
                let samples=mixer.mix_observed(|_,seq,_|{
                    next=(seq-start) as usize;
                    delay.push(sent[next-1].unwrap().elapsed().as_micros())
                });
                if mixer.totals().concealed>before && expected<N {
                    gaps.push((expected,due));
                }
                assert!(samples.iter().all(|v|v.is_finite()));
                i+=1;
            }
        }
    }
    // Use the same zero-based percentile rank as the driver and relay tests.
    for list in [
        &mut arrivals,
        &mut queue,
        &mut late,
        &mut encoding,
        &mut delay,
    ] {
        list.sort_unstable();
    }
    let percentile = |list: &[u128], p: usize| list[list.len() * p / 100];
    let totals = mixer.totals();
    // Replay exactly the same synthetic packets and mixer ticks. Only a
    // missing frame may borrow time already available before a hypothetical
    // stable 48 kHz / 480 sample device callback. No audio leaves memory.
    let replay = |grace: Duration| {
        let mut mixer = Mixer::default();
        let mut seen = 0;
        for (due, count) in &deadlines {
            while seen < *count {
                mixer.push(delivered[seen].1.clone());
                seen += 1;
            }
            if !grace.is_zero() && mixer.pending_packet() {
                while let Some((at, packet)) = delivered.get(seen) {
                    if *at > *due + grace {
                        break;
                    }
                    mixer.push(packet.clone());
                    seen += 1;
                    if !mixer.pending_packet() {
                        break;
                    }
                }
            }
            let _ = mixer.mix();
        }
        mixer.totals()
    };
    let strict = replay(Duration::ZERO);
    assert_eq!(
        (strict.received, strict.concealed),
        (totals.received, totals.concealed)
    );
    let margin = rble_core::audio::reorder_budget(48000, 480);
    let grace = replay(margin);
    println!(
        "PLAYOUT load={} margin_us={} strict={} grace={} strict_decoded={} grace_decoded={}",
        u8::from(loaded),
        margin.as_micros(),
        strict.concealed,
        grace.concealed,
        strict.received,
        grace.received
    );
    // Only timing aggregates. Never log sample data, addresses or IDs.
    let mut queued = 0;
    let mut near = 0;
    let mut later = 0;
    let mut missing = 0;
    let mut peak = 0;
    let mut shortest = u128::MAX;
    for (n, due) in gaps {
        if let Some(out) = sent[n] {
            shortest = shortest.min(due.saturating_duration_since(out).as_micros());
        }
        if let Some(at) = receipts.at[n] {
            let diff = at.saturating_duration_since(due).as_micros();
            if at <= due {
                queued += 1
            } else if diff <= 2500 {
                near += 1
            } else {
                later += 1
            }
            peak = peak.max(diff);
        } else {
            missing += 1;
        }
    }
    println!(
        "GAPS load={} in_queue={} near={} later={} missing={} max_late_us={} min_age_us={} relay_max_us={} schedule_max_us={} queue_max_us={}",
        u8::from(loaded),
        queued,
        near,
        later,
        missing,
        peak,
        if shortest == u128::MAX { 0 } else { shortest },
        arrivals.iter().max().unwrap_or(&0),
        late.iter().max().unwrap_or(&0),
        queue.iter().max().unwrap_or(&0)
    );
    if !arrivals.is_empty() && !delay.is_empty() {
        println!(
            "VOICE load={} frames={} relay_p50_us={} relay_p95_us={} relay_p99_us={} queue_p99_us={} schedule_p99_us={} encode_p99_us={} mix_p95_us={} received={} concealed={} fallbacks={} send_drops={} receive_drops={}",
            u8::from(loaded),
            arrivals.len(),
            percentile(&arrivals, 50),
            percentile(&arrivals, 95),
            percentile(&arrivals, 99),
            percentile(&queue, 99),
            percentile(&late, 99),
            percentile(&encoding, 99),
            percentile(&delay, 95),
            totals.received,
            totals.concealed,
            sender.quality().udp_fallbacks + listener.quality().udp_fallbacks,
            sender.quality().local_send_drops,
            listener.quality().local_receive_drops
        );
    }
    let missed = receipts.missing();
    if missed != 0 {
        report_udp_health(sender, listener, |n, at| {
            receipts.record(n, at);
        })
        .await;
    }
    println!(
        "RECEIPTS load={} expected={N} in_window={} after_window={} missing={} duplicates={} outside={}",
        u8::from(loaded),
        arrivals.len(),
        missed - receipts.missing(),
        receipts.missing(),
        receipts.duplicates,
        receipts.outside
    );
    assert_eq!((missed, receipts.duplicates, receipts.outside), (0, 0, 0));
    assert!(!delay.is_empty(), "no decoded audio");
    assert_eq!(
        sender.quality().udp_fallbacks + listener.quality().udp_fallbacks,
        0
    );
}

// This process starts with no in-memory gates, open views or authenticated
// session. The parent passes only synthetic object IDs in the environment.
#[tokio::test]
#[ignore = "launched by voice_attachments in the disposable media lab"]
async fn media_relaunch() {
    let ids = std::env::var("RBLE_REOPEN_IDS").expect("parent fixture");
    let [face, photo, video]: [i64; 3] = serde_json::from_str(&ids).unwrap();
    let root = PathBuf::from(std::env::var_os("RBLE_MEDIA_TEST_ROOT").unwrap());
    let ca = fs::read(root.join("certificates/ca.pem")).unwrap();
    let client = Client::new(ServerAddress::new("127.0.0.1").unwrap(), Some(&ca)).unwrap();
    let password = fs::read_to_string(root.join("private/test-reader.local")).unwrap();
    let user = client
        .login(
            "media_reader",
            password.trim(),
            &Device::native("relaunch".into()),
        )
        .await
        .unwrap();
    let base = user.media_usage().await.unwrap().public_base_url.unwrap();
    let cache = PreviewStore::new(&root, &user, &base).unwrap();
    let size = cache.cache(false).await.unwrap();
    assert!(size > 0);
    for target in [
        Preview::Avatar(face),
        Preview::Image(photo),
        Preview::Video(video),
    ] {
        assert!(cache.preview(&user, target).await.unwrap().is_file());
    }
    for id in [photo, video] {
        let file = cache.open(&user, id, &Default::default()).await.unwrap();
        assert!(file.cached && file.path.is_file());
        assert_eq!(file.video, id == video);
    }
    assert_eq!(cache.cache(false).await.unwrap(), size);
    user.logout().await.unwrap();
}

// A blocking worker owns a separate transfer runtime. Even if an assertion
// unwinds the voice test, cancel its download before Tokio waits for it.
#[cfg(feature = "audio")]
#[derive(Default)]
struct LoadTransfer(rble_core::files::Transfer);

#[cfg(feature = "audio")]
impl Drop for LoadTransfer {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

#[cfg(feature = "audio")]
#[tokio::test]
async fn failed_trial_stops_its_background_download() {
    let load = LoadTransfer::default();
    let worker = load.0.clone();
    let trial = tokio::spawn(async move {
        let _load = load;
        tokio::task::yield_now().await;
        panic!("simulated voice assertion");
    });
    assert!(trial.await.unwrap_err().is_panic());
    assert!(worker.is_cancelled());
}

// Socket tasks run outside the transfer future, as in all native clients.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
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
            fs::read_to_string(root.join("private/test-reader.local"))
                .unwrap()
                .trim(),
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
    let mut sending = owner.voice().await.unwrap();
    let channel = joined(&owner, &mut sending, 0).await.channel;
    let session = sending.roster().session;
    let mut listening = reader.voice().await.unwrap();
    joined(&reader, &mut listening, 0).await;
    let (media, _) = tokio::join!(
        owner.upload_file(key, "任意文件.exe", &original, &task),
        relay(&sending, &mut listening, 0)
    );
    let media = media.unwrap();
    let mut phases = std::iter::from_fn(|| rx.try_recv().ok()).map(|p| p.phase);
    assert_eq!(phases.next(), Some(Phase::Preparing));
    assert!(phases.any(|p| p == Phase::Transferring));
    assert!(phases.any(|p| p == Phase::Confirming));
    assert_eq!(owner.media_usage().await.unwrap().reserved_bytes, 0);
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
    let (downloaded, _) = tokio::join!(
        reader.download_file(&file, out.clone(), &t),
        relay(&sending, &mut listening, 100)
    );
    downloaded.unwrap();
    assert!(fs::read(&out).unwrap() == bytes);
    assert!(std::iter::from_fn(|| rx.try_recv().ok()).any(|p| p.done == file.bytes));
    let base = reader.media_usage().await.unwrap().public_base_url.unwrap();
    let cache = PreviewStore::new(&root, &reader, &base).unwrap();
    let other = root.join("another");
    let external = Transfer::default();
    let (_, ok) = tokio::join!(
        relay(&sending, &mut listening, 200),
        spectator.download_file(&file, other.clone(), &external)
    );
    ok.unwrap();
    assert!(fs::read(&other).unwrap() == bytes);
    let owner = owner.with_upload_cache(&root);
    let sender_cache = PreviewStore::new(&root, &owner, &base).unwrap();
    // Older local fixtures can exercise fallback. A pinned release must
    // expose primary geometry to readers before they request a thumbnail.
    let check_dimensions = |body: &chat::Content, upload_id| {
        assert_eq!(
            body.image_sizes,
            [chat::ImageSize {
                upload_id,
                width: 800,
                height: 450
            }]
        );
    };
    let verify_sizes = std::env::var_os("RBLE_VERIFY_IMAGE_SIZES").is_some();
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
        assert_eq!(cache.cache(false).await.unwrap(), 0);
        let own = sender_cache
            .preview(&owner, Preview::Avatar(face))
            .await
            .unwrap();
        assert!(cache.preview(&owner, Preview::Avatar(face)).await.is_err());
        let second = PreviewStore::new(&root, &reader, &base).unwrap();
        let (one, two) = tokio::join!(
            cache.preview(&reader, Preview::Avatar(face)),
            second.preview(&reader, Preview::Avatar(face)),
        );
        let path = one.unwrap();
        assert_eq!(path, two.unwrap());
        assert_ne!(own, path);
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
        // Every local encoded part can be opened after the upload. Only
        // the separate recipient's five public GETs may reach the test CDN.
        let own = PreviewStore::new(&root, &owner, &base).unwrap();
        let progress = Transfer::default();
        for (target, id) in [
            (Preview::Image(photo.id), photo.id),
            (Preview::Video(video.id), video.id),
        ] {
            assert!(own.preview(&owner, target).await.unwrap().is_file());
            let opened = own.open(&owner, id, &progress).await.unwrap();
            assert!(opened.cached && opened.path.is_file());
        }
        assert!(own.cache(false).await.unwrap() > 0);
        assert_eq!(own.cache(true).await.unwrap(), 0);
        assert!(cache.cache(false).await.unwrap() > 0);
        let view = reader.channel(0, None, None).await.unwrap();
        let post = view.messages.iter().find(|m| m.id == id).unwrap();
        let content = post.content.as_ref().unwrap();
        assert!(content.attachments == attachments);
        if verify_sizes {
            check_dimensions(content, photo.id);
        }
        // Concurrent cold reads from different views must share a single
        // download. Both callers still need independent authorization.
        let (one, two) = tokio::join!(
            cache.preview(&reader, Preview::Image(photo.id)),
            second.preview(&reader, Preview::Image(photo.id)),
        );
        let preview = one.unwrap();
        assert_eq!(preview, two.unwrap());
        assert_eq!(image::image_dimensions(&preview).unwrap(), (480, 270));
        assert_eq!(
            cache
                .preview(&reader, Preview::Image(photo.id))
                .await
                .unwrap(),
            preview
        );
        let (one, two) = tokio::join!(
            cache.preview(&reader, Preview::Video(video.id)),
            second.preview(&reader, Preview::Video(video.id)),
        );
        let poster = one.unwrap();
        assert_eq!(poster, two.unwrap());
        assert_eq!(image::image_dimensions(poster).unwrap(), (640, 360));
        let progress = Transfer::default();
        let (one, two) = tokio::join!(
            cache.open(&reader, video.id, &progress),
            second.open(&reader, video.id, &external),
        );
        let (opened, other) = (one.unwrap(), two.unwrap());
        assert!(opened.video && opened.path.extension().unwrap() == "mp4");
        assert!(other.video && other.path != opened.path);
        assert_ne!(opened.cached, other.cached);
        let movie = opened.path.clone();
        assert!(movie.is_file());
        drop(opened);
        assert!(!movie.exists() && other.path.is_file());
        // A new reader in this process must see the same original.
        let next = PreviewStore::new(&root, &reader, &base).unwrap();
        let replay = next.open(&reader, video.id, &progress).await.unwrap();
        assert!(replay.cached && replay.video && replay.path.is_file());
        let (one, two) = tokio::join!(
            cache.open(&reader, photo.id, &progress),
            second.open(&reader, photo.id, &external),
        );
        let (picture, parallel) = (one.unwrap(), two.unwrap());
        assert!(!picture.video && !parallel.video && picture.path != parallel.path);
        assert_ne!(picture.cached, parallel.cached);
        let again = next.open(&reader, photo.id, &progress).await.unwrap();
        assert!(again.cached);
        assert_eq!(image::image_dimensions(&again.path).unwrap(), (800, 450));
        assert!(next.cache(false).await.unwrap() > 0);
        assert_eq!(image::image_dimensions(&picture.path).unwrap(), (800, 450));
        (id, face, photo.id, video.id)
    };
    let (_, (id, face, photo, video)) =
        tokio::join!(relay(&sending, &mut listening, 300), transfer);
    assert_eq!(sending.roster().session, session);
    assert_eq!(sending.quality().local_send_drops, 0);
    assert_eq!(sending.quality().udp_fallbacks, 0);
    assert_eq!(listening.quality().local_receive_drops, 0);
    if std::env::var_os("RBLE_VERIFY_GROUP_MOVES").is_some() {
        use rble_core::admin::Operation;
        let id = reader.user.id as u64;
        let original_session = listening.roster().session;
        listening.sender().mute(true, true).await.unwrap();
        timeout(Duration::from_secs(5), async {
            while !listening
                .roster()
                .current()
                .is_some_and(|m| m.self_deafened && m.self_muted)
            {
                listening.next().await.unwrap();
            }
        })
        .await
        .expect("server did not acknowledge self-deafen");
        let choices = owner
            .administer(Operation::VoiceDestinations { id })
            .await
            .unwrap();
        let destination = choices["destinations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "语音测试")
            .expect("allowed destination");
        let move_request = Operation::VoiceMove {
            id,
            visit: choices["visit"].as_str().unwrap().to_owned(),
            instance: destination["instance"].as_str().unwrap().to_owned(),
        };
        let (result, _) = tokio::join!(
            owner.administer(move_request),
            joined(&reader, &mut listening, 101)
        );
        assert_eq!(result.unwrap()["ok"], true);
        assert_eq!(original_session, listening.roster().session);
        let roster = listening.roster();
        let me = roster.current().unwrap();
        assert!(me.self_muted && me.self_deafened);
        listening.sender().mute(false, false).await.unwrap();
        println!("PASS moderator voice move preserves session, self mute and deafen");
    } else {
        listening.sender().join(101).await.unwrap();
        joined(&reader, &mut listening, 101).await;
    }
    assert!(cache.preview(&reader, Preview::Image(photo)).await.is_ok());
    listening.sender().join(0).await.unwrap();
    joined(&reader, &mut listening, 0).await;
    assert!(cache.preview(&reader, Preview::Image(photo)).await.is_ok());
    // The CDN counts all GETs, including the new process. Require a matched
    // test as the harness can also exit successfully with zero selected.
    let run = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "media_relaunch", "--ignored"])
        .env("RBLE_REOPEN_IDS", format!("[{face},{photo},{video}]"))
        .output()
        .unwrap();
    assert!(run.status.success() && String::from_utf8_lossy(&run.stdout).contains("1 passed"));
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
    // No auto-open, partial file or replacement even on an existing path.
    let cancelled = Transfer::default();
    let (result, _) = tokio::join!(
        reader.download_file(&file, root.join("cancelled"), &cancelled),
        async {
            tokio::task::yield_now().await;
            cancelled.cancel()
        }
    );
    assert!(result.is_err() && !root.join("cancelled").exists());
    #[cfg(feature = "audio")]
    if std::env::var_os("RBLE_MEDIA_STRESS").is_some() {
        let mut sending = owner.voice().await.unwrap();
        let mut listening = reader.voice().await.unwrap();
        joined(&owner, &mut sending, 0).await;
        joined(&reader, &mut listening, 0).await;
        for (index, loaded) in [false, true, true, false].into_iter().enumerate() {
            let load = LoadTransfer::default();
            let stress = loaded.then(|| {
                let session = spectator.clone();
                let file = file.clone();
                let task = load.0.clone();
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
            drop(load);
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
    if verify_sizes {
        let page = reader.channel(private.clone(), None, None).await.unwrap();
        let post = page.messages.iter().find(|m| m.id == msg).unwrap();
        check_dimensions(post.content.as_ref().unwrap(), photo.id);
        println!("PASS image dimensions before channel and private previews");
    }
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
    assert_eq!(cache.cache(true).await.unwrap(), 0);
    assert!(view.path.is_file());
    owner.delete_file(file.id).await.unwrap();
    assert!(
        reader
            .download_file(&file, root.join("removed"), &Transfer::default())
            .await
            .is_err()
    );
    assert!(!root.join("removed").exists());
    // Exercise the default Member end-to-end, without granting a custom
    // role. A channel upload and a general-purpose file are separate rights.
    assert_eq!(reader.user.roles, vec![1]);
    assert_eq!(reader.user.permissions, "3841");
    let channel = reader.channel(0, None, None).await.unwrap();
    assert!(channel.access.upload && channel.access.send);
    let image = reader
        .upload_picture(root.join("photo.png"), Some(channel.channel.instance))
        .await
        .unwrap();
    let proof = reader
        .send_message(
            0,
            &Send {
                nonce: chat::nonce(),
                reply_to: None,
                body: Draft {
                    attachments: Some(vec![Attachment::Image {
                        upload_id: image.id,
                    }]),
                    ..Default::default()
                },
            },
        )
        .await
        .unwrap();
    assert!(
        owner
            .channel(0, None, None)
            .await
            .unwrap()
            .messages
            .iter()
            .any(|m| m.id == proof && m.author == reader.user.id)
    );
    reader.withdraw_message(0, proof).await.unwrap();
    assert!(matches!(
        reader
            .upload_file(key, "read-only.bin", &original, &Transfer::default())
            .await,
        Err(Error::Api(403, _))
    ));
    spectator.logout().await.unwrap();
    owner.logout().await.unwrap();
    reader.logout().await.unwrap();
}
