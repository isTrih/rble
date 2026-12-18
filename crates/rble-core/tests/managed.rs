//! Real, loopback-only TLS and encrypted UDP integration. Run with the Bun sandbox.
use opus::{Application, Channels, Decoder, Encoder};
use rble_core::{
    Client, Device, Error, ServerAddress,
    voice::{Event, Voice},
};
use std::{path::PathBuf, time::Duration};
use tokio::time::timeout;

async fn wait_for(v: &mut Voice, check: impl Fn(&rble_core::voice::Roster) -> bool) {
    timeout(Duration::from_secs(6), async {
        while !check(&v.roster()) {
            v.next().await.unwrap();
        }
    })
    .await
    .expect("voice state timeout")
}
fn frame() -> Vec<u8> {
    let mut encoder = Encoder::new(48000, Channels::Mono, Application::Voip).unwrap();
    let pcm: Vec<f32> = (0..960)
        .map(|n| (n as f32 * 440. * std::f32::consts::TAU / 48000.).sin() * 0.2)
        .collect();
    let mut data = vec![0; 512];
    let len = encoder.encode_float(&pcm, &mut data).unwrap();
    data.truncate(len);
    data
}
async fn listen(v: &mut Voice, session: u32, frame: u64, udp: bool) {
    timeout(Duration::from_secs(4), async {
        loop {
            if let Event::Audio { packet, via_udp } = v.next().await.unwrap()
                && packet.frame_number == frame
            {
                assert_eq!(packet.sender_session, session);
                assert_eq!(via_udp, udp);
                let mut decoder = Decoder::new(48000, Channels::Mono).unwrap();
                let mut pcm = [0f32; 960];
                assert_eq!(
                    decoder
                        .decode_float(&packet.opus_data, &mut pcm, false)
                        .unwrap(),
                    960
                );
                assert!(pcm.iter().any(|v| v.abs() > 0.001));
                break;
            }
        }
    })
    .await
    .expect("no relayed audio");
}
#[tokio::test]
#[ignore = "requires private loopback test stack"]
async fn real_voice_and_identity() {
    let data = PathBuf::from(std::env::var_os("RBLE_TEST_ROOT").expect("explicit sandbox root"));
    let ca = std::fs::read(data.join("certificates/ca.pem")).unwrap();
    let invite = std::fs::read_to_string(data.join("private/member.invite")).unwrap();
    let host = ServerAddress::new("127.0.0.1").unwrap();
    let untrusted = Client::new(host.clone(), None).unwrap();
    let device = Device {
        platform: "macos".into(),
        device_id: "integration-test".into(),
        app_version: "0.1".into(),
        icon_pack_version: 1,
    };
    assert!(
        untrusted
            .login("never", "untrusted", &device)
            .await
            .is_err()
    );
    let rejected = untrusted.check_connection().await;
    assert!(rejected.accounts_ms.is_err());
    assert!(matches!(rejected.voice_ms, Err(Error::Certificate)));
    assert!(rejected.udp_rtt_ms.is_none());
    let client = Client::new(host, Some(&ca)).unwrap();
    let checked = client.check_connection().await;
    assert!(checked.accounts_ms.is_ok() && checked.voice_ms.is_ok());
    assert!(matches!(checked.udp_rtt_ms, Some(Ok(_))));
    let secret = format!("{:032x}", rand::random::<u128>());
    let name = format!("qa_{:08x}", rand::random::<u32>());
    let (member, proof) = client
        .sign_in(&name, &secret, Some(&invite), &device, true)
        .await
        .unwrap();
    let proof = proof.unwrap();
    let mut another = device.clone();
    another.device_id = "other-install".into();
    assert!(matches!(
        client.resume(proof.credential().to_owned(), &another).await,
        Err(Error::Revoked)
    ));
    let (restored, cold) = client
        .resume(proof.credential().to_owned(), &device)
        .await
        .unwrap();
    assert_eq!(member.user.id, restored.user.id);
    assert!(matches!(member.profile().await, Err(Error::Revoked)));
    assert!(matches!(
        client.resume(proof.credential().to_owned(), &device).await,
        Err(Error::Revoked)
    ));
    let member = restored;
    let listener = client
        .register(&format!("{name}b"), &secret, &invite, &device)
        .await
        .unwrap();
    let mut events = member.events(None).await.unwrap();
    assert_eq!(events.next_event().await.unwrap()["type"], "ready");
    let guest = std::fs::read_to_string(data.join("voice/rble.ini")).unwrap();
    let guest = guest
        .lines()
        .find_map(|line| line.strip_prefix("serverpassword="))
        .unwrap();
    for (login, pw) in [
        ("Unregistered", guest),
        (&*name, "wrong"),
        ("SuperUser", guest),
    ] {
        assert!(matches!(
            Voice::connect(&client, login, pw).await,
            Err(Error::Rejected(3))
        ));
    }
    let mut direct = Voice::connect(&client, &name, &secret).await.unwrap();
    wait_for(&mut direct, |r| {
        r.current().and_then(|m| m.user_id).is_some()
    })
    .await;
    let identity = direct.roster().current().unwrap().user_id;
    assert_eq!(identity, Some(member.user.id as u32));
    drop(direct);
    let mut a = member.voice().await.unwrap();
    let mut b = listener.voice().await.unwrap();
    wait_for(&mut a, |r| r.members.len() == 2 && r.udp).await;
    wait_for(&mut b, |r| r.members.len() == 2 && r.udp).await;
    assert_eq!(a.roster().current().unwrap().user_id, identity);
    assert_eq!(a.roster().current().unwrap().channel, 0);
    let (sa, sb) = (a.roster().session, b.roster().session);
    let (tx, rx) = (a.sender(), b.sender());
    let renewed = member.renew(&cold, &device).await.unwrap();
    assert!(renewed.credential() != cold.credential());
    assert!(matches!(
        member.renew(&cold, &device).await,
        Err(Error::Revoked)
    ));
    assert!(member.profile().await.is_ok());
    assert_eq!(tx.max_bandwidth(), 558000);
    let opus = frame();
    assert!(tx.send_opus(2, opus.clone(), false).unwrap());
    assert!(rx.send_opus(2, opus.clone(), false).unwrap());
    tokio::time::sleep(Duration::from_millis(80)).await;
    tx.send_opus(4, opus.clone(), false).unwrap();
    rx.send_opus(4, opus.clone(), false).unwrap();
    listen(&mut b, sa, 4, true).await;
    listen(&mut a, sb, 4, true).await;
    tx.tunnel_only(true).await.unwrap();
    rx.tunnel_only(true).await.unwrap();
    tx.send_opus(6, opus.clone(), false).unwrap();
    rx.send_opus(6, opus.clone(), false).unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    tx.send_opus(8, opus.clone(), true).unwrap();
    rx.send_opus(8, opus, true).unwrap();
    listen(&mut b, sa, 8, false).await;
    listen(&mut a, sb, 8, false).await;
    // A listener who has never unmuted must be able to switch receive
    // paths without transmitting microphone data to the room.
    rx.mute(true, false).await.unwrap();
    rx.tunnel_only(false).await.unwrap();
    wait_for(&mut b, |r| r.udp && r.current().unwrap().self_muted).await;
    tx.send_opus(10, frame(), false).unwrap();
    listen(&mut b, sa, 10, true).await;
    tx.send_opus(12, vec![], true).unwrap();
    timeout(Duration::from_secs(2), async {
        loop {
            if let Event::Audio { packet, via_udp } = b.next().await.unwrap()
                && packet.frame_number == 12
            {
                assert!(via_udp && packet.is_terminator);
                assert_eq!(
                    opus::packet::get_nb_samples(&packet.opus_data, 48000).unwrap(),
                    480
                );
                break;
            }
        }
    })
    .await
    .expect("end marker not relayed");
    rx.tunnel_only(true).await.unwrap();
    wait_for(&mut b, |r| !r.udp).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    tx.send_opus(13, frame(), true).unwrap();
    listen(&mut b, sa, 13, false).await;
    #[cfg(feature = "audio")]
    {
        use rble_core::audio::{Engine, Options};
        let audio = Engine::start(
            tx.clone(),
            a.roster().visit,
            Options {
                deaf: true,
                ..Options::listen_only()
            },
        )
        .unwrap();
        // The test runtime is single-threaded. Keep the network task
        // parked between enqueuing PCM-derived speech and releasing PTT.
        // Both devices remain closed. The ordered tunnel must carry only
        // the new epoch's packet, even if the same key is pressed again.
        assert!(tx.send_opus(14, frame(), false).unwrap());
        audio.suspend_capture();
        assert!(tx.send_opus(16, frame(), true).unwrap());
        timeout(Duration::from_secs(3), async {
            loop {
                if let Event::Audio { packet, via_udp } = b.next().await.unwrap() {
                    assert_eq!(packet.sender_session, sa);
                    assert_eq!(packet.frame_number, 16);
                    assert!(!via_udp && packet.is_terminator);
                    break;
                }
            }
        })
        .await
        .expect("new PTT epoch was lost");
    }
    tx.mute(true, true).await.unwrap();
    wait_for(&mut b, |r| {
        r.members
            .get(&sa)
            .is_some_and(|u| u.self_deafened && u.self_muted)
    })
    .await;
    tx.mute(false, false).await.unwrap();
    wait_for(&mut b, |r| {
        r.members
            .get(&sa)
            .is_some_and(|u| !u.self_deafened && !u.self_muted)
    })
    .await;
    let history = member.connections().await.unwrap();
    assert!(history.iter().any(|event| event.source == "voice"));
    assert!(history.iter().any(|event| event.source == "ws"));
    member.logout().await.unwrap();
    assert!(matches!(
        client
            .resume(renewed.credential().to_owned(), &device)
            .await,
        Err(Error::Revoked)
    ));
    assert!(matches!(member.profile().await, Err(Error::Revoked)));
    timeout(Duration::from_secs(4), async {
        while a.next().await.is_ok() {}
    })
    .await
    .expect("voice not revoked");
    timeout(Duration::from_secs(4), async {
        while events.next_event().await.is_ok() {}
    })
    .await
    .expect("WebSocket not revoked");
    wait_for(&mut b, |r| !r.members.contains_key(&sa)).await;
    assert!(listener.profile().await.is_ok());
    listener.logout().await.unwrap();
}
