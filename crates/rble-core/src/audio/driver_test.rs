//! Optional wall-clock check through the private Linux relay. One real
//! output driver supplies the clock for both ends. Its ring receives only
//! silence. No capture device opens, and no audio is recorded or persisted.
use super::*;
use crate::{
    Client, Device as Installation, ServerAddress,
    audio::{
        Options, Processor,
        mixer::{Microphone, Mixer},
    },
    voice::{Event, Voice},
};
use std::{collections::VecDeque, path::PathBuf, sync::mpsc, thread};
use tokio::time::timeout;

const COUNT: usize = 1200;
async fn ready(link: &mut Voice) {
    timeout(Duration::from_secs(6), async {
        while !link.roster().udp || link.roster().members.len() < 2 {
            link.next().await.unwrap();
        }
    })
    .await
    .expect("no loopback UDP");
}

fn report(name: &str, values: &mut [Duration]) -> Duration {
    values.sort_unstable();
    let at = |p: usize| values[(values.len() - 1) * p / 100];
    let ms = |p| at(p).as_secs_f64() * 1000.;
    eprintln!(
        "{name} ms p50 {:.3} p95 {:.3} p99 {:.3} max {:.3}",
        ms(50),
        ms(95),
        ms(99),
        ms(100)
    );
    at(99)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs private test CA, isolated server and 48 kHz output hardware"]
async fn driver_clocked_relay() {
    let root = PathBuf::from(std::env::var_os("RBLE_TEST_ROOT").expect("explicit sandbox root"));
    let ca = std::fs::read(root.join("certificates/ca.pem")).unwrap();
    let invite = std::fs::read_to_string(root.join("private/member.invite")).unwrap();
    let client = Client::new(ServerAddress::new("127.0.0.1").unwrap(), Some(&ca)).unwrap();
    let id = format!("da_{:016x}", rand::random::<u64>());
    let password = format!("{:032x}", rand::random::<u128>());
    let device = Installation::native("silent-driver".into());
    let alice = client
        .register(&id, &password, invite.trim(), &device)
        .await
        .unwrap();
    let bob = client
        .register(&format!("{id}_b"), &password, invite.trim(), &device)
        .await
        .unwrap();
    let (mut a, mut b) = (alice.voice().await.unwrap(), bob.voice().await.unwrap());
    ready(&mut a).await;
    ready(&mut b).await;
    let source = a.roster().session;
    let tx = a.sender();
    let (out, incoming) = mpsc::sync_channel(96);
    let worker = thread::current();
    let listen = tokio::spawn(async move {
        while let Ok(event) = b.next().await {
            if let Event::Audio { packet, via_udp } = event
                && packet.sender_session == source
            {
                if out.try_send((Instant::now(), packet, via_udp)).is_err() {
                    break;
                }
                worker.unpark();
            }
        }
    });

    let meter = Arc::new(Meter::default());
    // Read the digital silence reference as a sample clock. No Input is created.
    let gate = Arc::new(Gate(Default::default()));
    gate.set(&Options {
        muted: false,
        ..Default::default()
    });
    let epoch = gate.revision();
    let (stream, mut output) = Output::open("", gate, thread::current(), meter.clone()).unwrap();
    assert_eq!(
        output.capacity * 10,
        RATE as usize,
        "test requires a 48 kHz default output"
    );
    let mut mic = Microphone::new().unwrap();
    let mut dsp = Processor::new(true, true).unwrap();
    let mut mixer = Mixer::default();
    let mut sent = Vec::with_capacity(COUNT);
    let mut relay = Vec::with_capacity(COUNT);
    let mut rendered = Vec::with_capacity(COUNT);
    let mut markers = VecDeque::<(usize, Instant)>::new();
    let mut submitted = 0;
    let mut warmup = 50;
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    let scheduling = super::super::Scheduling::for_mixer();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(18) {
        assert!(!output.failed());
        // A marker passes when the driver has consumed the corresponding
        // first sample. Worker wake-up jitter is included in this upper bound.
        let played = output.schedule.rendered.load(Ordering::Acquire);
        assert_eq!(output.schedule.discarded.load(Ordering::Relaxed), 0);
        assert!(played <= submitted);
        while markers
            .front()
            .is_some_and(|(position, _)| *position < played)
        {
            rendered.push(markers.pop_front().unwrap().1.elapsed());
        }
        if rendered.len() == COUNT
            || sent
                .last()
                .is_some_and(|last: &Instant| last.elapsed() > Duration::from_secs(1))
        {
            break;
        }
        for (at, packet, udp) in incoming.try_iter() {
            assert!(udp);
            relay.push(at.duration_since(sent[packet.frame_number as usize - 1]));
            mixer.push(packet);
        }
        let mut retry = None;
        while output.needs_audio() {
            if mixer.pending_packet()
                && let Some(deadline) = output.deadline()
            {
                retry = Some(deadline);
                break;
            }
            if !mixer.silent() {
                let decoded = mixer.mix_observed(|_, number, offset| {
                    markers.push_back((submitted + offset, sent[number as usize - 1]));
                });
                assert!(decoded.iter().all(|v| v.is_finite() && v.abs() <= 1.));
            }
            output.send(epoch, &[0.; TICK]).unwrap();
            submitted += TICK;
        }
        while let Some(silence) = output.reference.read(epoch).unwrap() {
            assert_eq!(silence, [0.; TICK]);
            if warmup > 0 {
                warmup -= 1;
                continue;
            }
            if sent.len() >= COUNT {
                break;
            }
            let mut wave = std::array::from_fn(|i| {
                0.22 * (i as f32 * std::f32::consts::TAU * 200. / RATE as f32).sin()
            });
            sent.push(Instant::now());
            dsp.process(&mut wave, || silence).unwrap();
            let packet = mic.encode(&mut wave, true).unwrap().unwrap();
            assert!(
                tx.send_opus(sent.len() as u64, packet, sent.len() == COUNT)
                    .unwrap()
            );
        }
        if let Some(deadline) = retry {
            thread::park_timeout(deadline.saturating_duration_since(Instant::now()));
            output.check_wakeup(deadline);
        } else {
            thread::park_timeout(Duration::from_millis(100));
        }
    }
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    {
        let registered = scheduling.0.is_some();
        drop(scheduling);
        eprintln!("Mixer audio class accepted: {registered}");
    }
    drop(stream);
    listen.abort();
    drop(a);
    alice.logout().await.unwrap();
    bob.logout().await.unwrap();
    let stats = mixer.totals();
    eprintln!(
        "Driver {} samples, received {}/{COUNT}, rendered {}, concealed {} ticks, xruns {}, output short {} samples, grace {}",
        output.schedule.target.load(Ordering::Relaxed),
        relay.len(),
        rendered.len(),
        stats.concealed,
        meter.snapshot().driver_xruns,
        output.schedule.short.load(Ordering::Relaxed),
        output.grace_enabled
    );
    assert_eq!(meter.snapshot().input_us, None);
    assert_eq!(sent.len(), COUNT);
    assert!(relay.len() * 100 >= 99 * COUNT && rendered.len() * 100 >= 99 * COUNT);
    assert!(report("DSP, encode and relay", &mut relay) < Duration::from_millis(30));
    assert!(report("DSP to silent callback", &mut rendered) < Duration::from_millis(100));
}
