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

/// Timestamps stay local to the synthetic, single-speaker fixture. Record
/// actual playout decisions and attribute them only once the stream is over:
/// a frame missing at its deadline can still be received and played later.
#[derive(Clone, Copy)]
struct Arrival {
    socket: Instant,
    delivered: Instant,
    mixed: Instant,
}

#[derive(Debug, Default, PartialEq)]
struct Gaps {
    not_sent: usize,
    send_queue: usize,
    not_received: usize,
    transport: usize,
    delivery: usize,
    mixer: usize,
    buffered: usize,
}

impl Gaps {
    fn record(
        &mut self,
        due: Instant,
        encoded: Option<Instant>,
        dequeued: Option<Instant>,
        arrival: Option<Arrival>,
    ) {
        if encoded.is_none_or(|at| at > due) {
            self.not_sent += 1;
        } else if dequeued.is_none_or(|at| at > due) {
            self.send_queue += 1;
        } else if let Some(a) = arrival {
            if a.socket > due {
                self.transport += 1;
            } else if a.delivered > due {
                self.delivery += 1;
            } else if a.mixed > due {
                self.mixer += 1;
            } else {
                self.buffered += 1;
            }
        } else {
            self.not_received += 1;
        }
    }
}

#[test]
fn late_audio_and_missing_audio_are_distinct_at_the_device_clock() {
    let t = Instant::now();
    let ms = |n| t + Duration::from_millis(n);
    let encoded = Some(ms(1));
    let dequeued = Some(ms(2));
    let arrived = Some(Arrival {
        socket: ms(3),
        delivered: ms(5),
        mixed: ms(7),
    });
    let mut gaps = Gaps::default();
    for n in [0, 1, 2, 4, 6, 8] {
        gaps.record(ms(n), encoded, dequeued, arrived);
    }
    gaps.record(ms(8), encoded, dequeued, None);
    assert_eq!(
        gaps,
        Gaps {
            not_sent: 1,
            send_queue: 1,
            not_received: 1,
            transport: 1,
            delivery: 1,
            mixer: 1,
            buffered: 1
        }
    );
    // Two waits for the same number must both count, even if the send
    // task eventually discards an expired packet without a dequeue event.
    for n in [8, 18] {
        gaps.record(ms(n), encoded, None, None);
    }
    assert_eq!(gaps.send_queue, 3);
    assert_eq!(gaps.not_received, 1);
}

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
    if values.is_empty() {
        return Duration::MAX;
    }
    values.sort_unstable();
    // Match the zero-based rank of the relay and simulated playout checks.
    let at = |p: usize| values[(values.len() * p / 100).min(values.len() - 1)];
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

#[test]
fn driver_p99_includes_the_first_of_twelve_slow_ticks_in_1200() {
    let mut times = [Duration::ZERO; COUNT];
    let limit = Duration::from_millis(100);
    times[..COUNT / 100].fill(limit);
    assert_eq!(report("rank", &mut times), limit);
    assert_eq!(report("empty", &mut []), Duration::MAX);
}

#[test]
#[ignore = "needs private test CA, isolated server and 48 kHz output hardware"]
fn driver_clocked_relay() {
    let root = PathBuf::from(std::env::var_os("RBLE_TEST_ROOT").expect("explicit sandbox root"));
    let ca = std::fs::read(root.join("certificates/ca.pem")).unwrap();
    let invite = std::fs::read_to_string(root.join("private/member.invite")).unwrap();
    let id = format!("da_{:016x}", rand::random::<u64>());
    let password = format!("{:032x}", rand::random::<u128>());
    let device = Installation::native("silent-driver".into());
    // Match two independent native clients. Each endpoint owns a voice
    // worker. Neither socket task can migrate to the other endpoint.
    let connect = |name: &str| {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let client = Client::new(ServerAddress::new("127.0.0.1").unwrap(), Some(&ca)).unwrap();
        let user = rt
            .block_on(client.register(name, &password, invite.trim(), &device))
            .unwrap();
        let link = rt.block_on(user.voice()).unwrap();
        (rt, user, link)
    };
    let (sender, alice, mut a) = connect(&id);
    let (receiver, bob, mut b) = connect(&format!("{id}_b"));
    sender.block_on(ready(&mut a));
    receiver.block_on(ready(&mut b));
    let source = a.roster().session;
    let tx = a.sender();
    let mut clock = tx.trace_dequeue(COUNT);
    let (out, incoming) = mpsc::sync_channel(96);
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let worker = thread::current();
    let listen = receiver.spawn(async move {
        let receive = async {
            while let Ok((socket, event)) = b.next_timed().await {
                if let Event::Audio { packet, via_udp } = event
                    && packet.sender_session == source
                {
                    assert!(
                        out.try_send((socket, Instant::now(), packet, via_udp))
                            .is_ok(),
                        "driver test listener overflow"
                    );
                    worker.unpark();
                }
            }
        };
        tokio::select! {
            _ = stopped => (),
            _ = receive => panic!("driver test voice connection closed"),
        }
        b.quality()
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
    let mut encoded = Vec::with_capacity(COUNT);
    let mut arrivals = vec![None; COUNT];
    let mut missed = Vec::with_capacity(COUNT);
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
        for (socket, delivered, packet, udp) in incoming.try_iter() {
            assert!(udp);
            let i = packet.frame_number as usize - 1;
            let arrival = Arrival {
                socket,
                delivered,
                mixed: Instant::now(),
            };
            assert!(arrivals[i].replace(arrival).is_none(), "duplicate frame");
            relay.push(delivered.duration_since(sent[i]));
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
                let before = mixer.totals().concealed;
                let due = Instant::now();
                let decoded = mixer.mix_observed(|_, number, offset| {
                    markers.push_back((submitted + offset, sent[number as usize - 1]));
                });
                let after = mixer.totals();
                if after.concealed != before {
                    // This fixture sends only 10 ms frames from one talker.
                    assert_eq!(after.concealed - before, 1);
                    missed.push((after.last_gap as usize - 1, due));
                }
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
            encoded.push(Instant::now());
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
    // A missing frame may still arrive. Keep the next uplink heartbeat
    // and any stragglers separate from both acceptance and mixer statistics.
    let mut after = 0;
    if relay.len() < COUNT {
        let until = Instant::now() + Duration::from_millis(4500);
        let mut late = [false; COUNT];
        while let Ok((_, _, packet, udp)) =
            incoming.recv_timeout(until.saturating_duration_since(Instant::now()))
        {
            let i = packet.frame_number as usize - 1;
            assert!(udp && arrivals[i].is_none() && !late[i]);
            late[i] = true;
            after += 1;
        }
    }
    let sent_quality = a.quality();
    stop.send(()).unwrap();
    let received_quality = receiver.block_on(listen).unwrap();
    eprintln!(
        "Driver UDP in_window={} after_window={} missing={} uplink_good={} uplink_lost={} uplink_late={} send_drops={} receive_drops={} io_errors={} rejected={} fallbacks={}",
        relay.len(),
        after,
        COUNT - relay.len() - after,
        sent_quality.uplink_good,
        sent_quality.uplink_lost,
        sent_quality.uplink_late,
        sent_quality.local_send_drops,
        received_quality.local_receive_drops,
        sent_quality.udp_io_errors + received_quality.udp_io_errors,
        received_quality.udp_rejected,
        sent_quality.udp_fallbacks + received_quality.udp_fallbacks
    );
    drop(a);
    sender.block_on(alice.logout()).unwrap();
    receiver.block_on(bob.logout()).unwrap();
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
    let mut dequeued = vec![None; COUNT];
    while let Ok((number, at)) = clock.try_recv() {
        assert!(dequeued[number as usize - 1].replace(at).is_none());
    }
    assert_eq!(missed.len() as u64, stats.concealed);
    let mut gaps = Gaps::default();
    for (i, due) in missed {
        gaps.record(
            due,
            encoded.get(i).copied(),
            dequeued.get(i).copied().flatten(),
            arrivals.get(i).copied().flatten(),
        );
    }
    eprintln!(
        "Driver gaps not_sent={} send_queue={} not_received={} transport={} delivery={} mixer={} buffered={}",
        gaps.not_sent,
        gaps.send_queue,
        gaps.not_received,
        gaps.transport,
        gaps.delivery,
        gaps.mixer,
        gaps.buffered
    );
    // Transport includes packet framing, both socket tasks and the relay.
    // These are application timestamps, not hardware or network timestamps.
    let mut encode = Vec::with_capacity(COUNT);
    let mut queue = Vec::with_capacity(COUNT);
    let mut transport = Vec::with_capacity(COUNT);
    let mut delivery = Vec::with_capacity(COUNT);
    let mut pending = Vec::with_capacity(COUNT);
    for (i, a) in arrivals.into_iter().enumerate() {
        encode.push(encoded[i] - sent[i]);
        if let Some(at) = dequeued[i] {
            queue.push(at - encoded[i]);
        }
        if let Some(a) = a {
            transport.push(a.socket - dequeued[i].expect("received before sending"));
            delivery.push(a.delivered - a.socket);
            pending.push(a.mixed - a.delivered);
        }
    }
    report("Driver DSP and Opus", &mut encode);
    report("Driver send queue", &mut queue);
    report("Driver transport", &mut transport);
    report("Driver socket to event", &mut delivery);
    report("Driver event to mixer", &mut pending);
    // Keep the complete breakdown on failed runs, too.
    let relay_p99 = report("DSP, encode and relay", &mut relay);
    let rendered_p99 = report("DSP to silent callback", &mut rendered);
    assert!(relay.len() * 100 >= 99 * COUNT && rendered.len() * 100 >= 99 * COUNT);
    assert!(relay_p99 < Duration::from_millis(30));
    assert!(rendered_p99 < Duration::from_millis(100));
}
