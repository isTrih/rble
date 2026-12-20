//! A loopback NAT fixture. Only the UDP source port changes. The TLS socket
//! stays connected and the router never reads the contents of a datagram.
use super::*;
use crate::{Device, ServerAddress};
use std::path::PathBuf;
use tokio::time::sleep;

async fn route(voice: &mut Voice, udp: bool) {
    timeout(Duration::from_secs(3), async {
        while voice.roster().udp != udp {
            voice.next().await.unwrap();
        }
    })
    .await
    .expect("transport switch timed out");
}
async fn audible(sender: &Voice, receiver: &mut Voice, udp: bool, frame: u64) {
    let tx = sender.sender();
    // The server processes the return marker and media on different sockets.
    sleep(Duration::from_millis(35)).await;
    assert!(tx.send_opus(frame, SILENCE.to_vec(), true).unwrap());
    timeout(Duration::from_secs(1), async {
        loop {
            if let Event::Audio { packet, via_udp } = receiver.next().await.unwrap()
                && packet.frame_number == frame
                && packet.sender_session == sender.roster().session
            {
                assert_eq!(via_udp, udp);
                assert_eq!(packet.opus_data, SILENCE);
                break;
            }
        }
    })
    .await
    .expect("no media on selected route");
}

#[tokio::test]
#[ignore = "requires loopback managed Linux server and channel fixtures"]
async fn return_to_same_channel_never_plays_or_sends_previous_visit() {
    let root = PathBuf::from(std::env::var_os("RBLE_TEST_ROOT").expect("sandbox required"));
    let ca = std::fs::read(root.join("certificates/ca.pem")).unwrap();
    let invite = std::fs::read_to_string(root.join("private/member.invite")).unwrap();
    let client = Client::new(ServerAddress::new("127.0.0.1").unwrap(), Some(&ca)).unwrap();
    let name = format!("visit_{:016x}", rand::random::<u64>());
    let secret = format!("{:032x}", rand::random::<u128>());
    let device = Device::native("visit-isolation".into());
    let alice = client
        .register(&name, &secret, invite.trim(), &device)
        .await
        .unwrap();
    let bob = client
        .register(&format!("{name}b"), &secret, invite.trim(), &device)
        .await
        .unwrap();
    let mut a = alice.voice().await.unwrap();
    let mut b = bob.voice().await.unwrap();
    let (tx, rx) = (a.sender(), b.sender());
    tx.tunnel_only(true).await.unwrap();
    rx.tunnel_only(true).await.unwrap();
    let original = a.roster().visit;
    // Read the published roster without polling the event queue. TCP gives
    // a definite ordering for old media, confirmations and new media.
    let wait = async |voice: &Voice, channel: u32, queued: usize| {
        timeout(Duration::from_secs(4), async {
            loop {
                let roster = voice.roster();
                if roster.current().is_some_and(|m| m.channel == channel)
                    && !roster.udp
                    && roster.members.len() >= 2
                    && voice.events.len() >= queued
                {
                    break;
                }
                sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("visit confirmation timed out");
    };
    wait(&a, 0, 0).await;
    wait(&b, 0, 0).await;
    sleep(Duration::from_millis(50)).await;
    assert!(rx.send_opus(1, SILENCE.to_vec(), false).unwrap());
    wait(&a, 0, 1).await;
    tx.join(101).await.unwrap();
    wait(&a, 101, 1).await;
    tx.join(0).await.unwrap();
    wait(&a, 0, 1).await;
    let current = a.roster().visit;
    assert_eq!(current, original + 2);
    // Even with the newest capture epoch, an audio worker still processing
    // an earlier room cannot send into this one. The new frame must pass.
    let epoch = tx.capture_epoch();
    assert!(
        tx.send_captured(epoch, original, 2, SILENCE.to_vec(), false, 0)
            .unwrap()
    );
    assert!(
        tx.send_captured(epoch, current, 3, SILENCE.to_vec(), false, 26)
            .unwrap()
    );
    assert!(rx.send_opus(4, SILENCE.to_vec(), true).unwrap());
    let first = async |voice: &mut Voice| {
        timeout(Duration::from_secs(3), async {
            loop {
                if let Event::Audio { packet, via_udp } = voice.next().await.unwrap() {
                    assert!(!via_udp);
                    assert_eq!(packet.opus_data, SILENCE);
                    assert_eq!(
                        packet.rble_speech_db, 0,
                        "capture metadata stays on the uplink"
                    );
                    break (packet.frame_number, packet.volume_adjustment);
                }
            }
        })
        .await
        .expect("visit media timed out")
    };
    // Legacy frames carry no gain override. A -26 dBFS voice receives +6 dB
    // from the relay, without decoding or modifying a byte of the Opus data.
    assert_eq!(first(&mut a).await, (4, 0.));
    assert_eq!(first(&mut b).await, (3, 2.));
    assert!(
        tx.send_captured(epoch, current, 5, SILENCE.to_vec(), false, 5)
            .unwrap()
    );
    assert_eq!(first(&mut b).await, (5, 0.25));
    assert_eq!(a.quality().local_send_drops, 0);
    assert_eq!(a.quality().local_receive_drops, 0);
    alice.logout().await.unwrap();
    bob.logout().await.unwrap();
}

#[tokio::test]
#[ignore = "requires private Linux voice server on loopback"]
async fn nat_port_change_and_tunnel_recovery() {
    let root = PathBuf::from(std::env::var_os("RBLE_TEST_ROOT").expect("sandbox required"));
    let ca = std::fs::read(root.join("certificates/ca.pem")).unwrap();
    let invite = std::fs::read_to_string(root.join("private/member.invite")).unwrap();
    let client = Client::new(ServerAddress::new("127.0.0.1").unwrap(), Some(&ca)).unwrap();
    let name = format!("nat_{:016x}", rand::random::<u64>());
    let secret = format!("{:032x}", rand::random::<u128>());
    let device = Device::native("loopback-recovery".into());
    let a = client
        .register(&name, &secret, &invite, &device)
        .await
        .unwrap();
    let b = client
        .register(&format!("{name}b"), &secret, &invite, &device)
        .await
        .unwrap();
    let link = Link::handshake(&client, &name, &secret).await.unwrap();
    let client_udp = link.udp.as_ref().unwrap();
    let destination = client_udp.peer_addr().unwrap();
    assert!(destination.ip().is_loopback());
    let router = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    router
        .connect(client_udp.local_addr().unwrap())
        .await
        .unwrap();
    client_udp
        .connect(router.local_addr().unwrap())
        .await
        .unwrap();
    let (cut, mut changes) = watch::channel(false);
    // Exercise both a distant, stable path and a short burst of loss
    // before changing NAT bindings. Never inspect the encrypted payload.
    let delay = Arc::new(AtomicU32::new(185));
    let drop_count = Arc::new(AtomicU32::new(0));
    let down_delay = delay.clone();
    let skip = drop_count.clone();
    let local_endpoint = router.clone();
    let network = tokio::spawn(async move {
        let mut uplink = connect_udp(destination).await.unwrap();
        let mut upstream = [0; MAX_MEDIA + 4];
        let mut downstream = [0; MAX_MEDIA + 4];
        let mut blocked = false;
        let mut outage = 0;
        let mut packets = 0;
        loop {
            tokio::select! {
                result=changes.changed()=>{
                    if result.is_err() {break;}
                    blocked = *changes.borrow_and_update();
                    if blocked {
                        outage+=1;
                        packets=0;
                        let old=uplink.local_addr().unwrap();
                        uplink=connect_udp(destination).await.unwrap();
                        assert_ne!(old.port(),uplink.local_addr().unwrap().port());
                    }
                }
                n=router.recv(&mut upstream)=>{
                    if !blocked {
                        if skip.load(Ordering::Relaxed) != 0 {
                            skip.fetch_sub(1,Ordering::Relaxed);
                            continue
                        }
                        packets+=1;
                        // On the second recovery pass only the probe, then lose
                        // the route selection marker. Forward all later packets.
                        if outage!=2 || packets!=2 {
                            uplink.send(&upstream[..n.unwrap()]).await.unwrap();
                        }
                    }
                }
                n=uplink.recv(&mut downstream)=>{
                    if blocked {continue}
                    let hold = down_delay.load(Ordering::Relaxed);
                    let data = &downstream[..n.unwrap()];
                    if hold == 0 {
                        router.send(data).await.unwrap();
                    } else {
                        let socket=router.clone();
                        let packet=data.to_vec();
                        tokio::spawn(async move {
                            sleep(Duration::from_millis(u64::from(hold))).await;
                            socket.send(&packet).await.unwrap();
                        });
                    }
                }
            }
        }
    });
    let mut listener = Voice::spawn(link);
    let mut source = b.voice().await.unwrap();
    route(&mut source, true).await;
    route(&mut listener, true).await;
    let session = listener.roster().session;
    let channel = listener.roster().current().unwrap().channel;
    // An incomplete datagram is counted without falling back or touching
    // media queues. The router never inspects individual voice packets.
    let rejected = listener.quality().udp_rejected;
    local_endpoint.send(&[0; 3]).await.unwrap();
    audible(&source, &mut listener, true, 1).await;
    assert_eq!(listener.quality().udp_rejected, rejected + 1);
    assert_eq!(listener.quality().udp_io_errors, 0);
    assert_eq!(listener.quality().local_receive_drops, 0);
    sleep(Duration::from_millis(1100)).await;
    let rtt = listener.quality().udp_rtt_ms.unwrap();
    assert!(rtt >= 180);
    assert_eq!(listener.quality().udp_fallbacks, 0);
    delay.store(0, Ordering::Relaxed);
    timeout(Duration::from_secs(2), async {
        while listener.quality().udp_rtt_ms.is_none_or(|v| v >= 100) {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("probe RTT did not recover");
    drop_count.store(2, Ordering::Relaxed);
    sleep(Duration::from_millis(620)).await;
    assert_eq!(drop_count.load(Ordering::Relaxed), 0);
    assert_eq!(listener.quality().udp_fallbacks, 0);
    assert!(listener.roster().udp);
    eprintln!("Stable {rtt} ms RTT, then two lost probes on a fast path: no false fallback");
    audible(&source, &mut listener, true, 2).await;
    for round in 1..=2 {
        let start = Instant::now();
        cut.send_replace(true);
        route(&mut listener, false).await;
        let fallback = start.elapsed();
        assert_eq!(listener.quality().udp_fallbacks, round);
        assert_eq!(listener.quality().udp_rtt_ms, None);
        audible(&source, &mut listener, false, 10 * round as u64).await;
        let resume = Instant::now();
        cut.send_replace(false);
        route(&mut listener, true).await;
        eprintln!(
            "UDP outage {round}: fallback {fallback:?}, restore {:?}",
            resume.elapsed()
        );
        assert!(fallback < Duration::from_millis(490));
        assert!(resume.elapsed() < Duration::from_millis(400));
        assert_eq!(session, listener.roster().session);
        assert_eq!(channel, listener.roster().current().unwrap().channel);
        assert!(listener.quality().udp_rtt_ms.is_some());
        assert!(listener.quality().tcp_rtt_ms.is_some());
        if round == 2 {
            audible(&source, &mut listener, false, 27).await;
            sleep(Duration::from_millis(365)).await;
        }
        audible(&source, &mut listener, true, 10 * round as u64 + 1).await;
        audible(&listener, &mut source, true, 10 * round as u64 + 2).await;
    }
    drop(cut);
    network.await.unwrap();
    a.logout().await.unwrap();
    b.logout().await.unwrap();
}
