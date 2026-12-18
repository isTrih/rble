//! Reproducible real-time loopback through the Linux voice server. The timer
//! spans pre-encode PCM to post-decode PCM. It deliberately excludes audio
//! hardware, network outside this host, frame assembly and the jitter buffer.
//! The second pass also runs the same noise reduction and AEC as a live mic.
//! A second measurement replays actual arrival timestamps through the production
//! mixer and a simulated device clock. It reports the first sample of each tick.
#![cfg(feature = "audio")]
#[path = "common/duplex.rs"]
mod duplex;
#[path = "common/signal.rs"]
mod signal;
use opus::{Channels, Decoder};
use rble_core::{
    Client, Device, ServerAddress,
    audio::{
        Processor,
        mixer::{FRAME, Microphone, Mixer, RATE, TICK},
        playback_target,
    },
    media::Audio,
    voice::{Event, Voice},
};
use signal::{delay_samples, voice_frame};
use std::{path::PathBuf, time::Duration};
use tokio::time::{Instant, MissedTickBehavior, interval, timeout};

const STEP: u64 = (FRAME / TICK) as u64;
const PERIOD: Duration = Duration::from_millis(10 * STEP);
const COUNT: usize = RATE as usize * 8 / FRAME;
async fn ready(voice: &mut Voice) {
    timeout(Duration::from_secs(6), async {
        while !voice.roster().udp || voice.roster().members.len() < 2 {
            voice.next().await.unwrap();
        }
    })
    .await
    .expect("voice not ready");
}
fn report(label: &str, values: &mut [Duration]) {
    assert!(!values.is_empty());
    values.sort_unstable();
    let at = |q: usize| values[(values.len() - 1) * q / 100].as_secs_f64() * 1e3;
    eprintln!(
        "{label} ms  p50 {:.3}  p95 {:.3}  p99 {:.3}  max {:.3}",
        at(50),
        at(95),
        at(99),
        at(100)
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "real Linux voice relay, private loopback sandbox"]
async fn paced_opus_relay() {
    measure(false).await;
    measure(true).await;
}
async fn measure(processed: bool) {
    eprintln!("Noise suppression and AEC: {processed}");
    let root = PathBuf::from(std::env::var_os("RBLE_TEST_ROOT").unwrap());
    let ca = std::fs::read(root.join("certificates/ca.pem")).unwrap();
    let invite = std::fs::read_to_string(root.join("private/member.invite")).unwrap();
    let client = Client::new(ServerAddress::new("127.0.0.1").unwrap(), Some(&ca)).unwrap();
    let suffix = format!("{:016x}", rand::random::<u64>());
    let device = Device::native("relay-latency".into());
    let secret = format!("{:032x}", rand::random::<u128>());
    let alice = client
        .register(&format!("va_{suffix}"), &secret, invite.trim(), &device)
        .await
        .unwrap();
    let bob = client
        .register(&format!("vb_{suffix}"), &secret, invite.trim(), &device)
        .await
        .unwrap();
    let (mut a, mut b) = (alice.voice().await.unwrap(), bob.voice().await.unwrap());
    ready(&mut a).await;
    ready(&mut b).await;
    let tx = a.sender();
    let source = a.roster().session;
    let mut mic = Microphone::new().unwrap();
    let mut processor = Processor::new(processed, processed);
    let mut dsp_time = Vec::with_capacity(COUNT);
    let mut decoder = Decoder::new(RATE, Channels::Mono).unwrap();
    let mut sent = vec![None; COUNT];
    let mut trace = Vec::with_capacity(COUNT);
    let mut encode = Vec::new();
    let mut decode = Vec::new();
    let mut latency = Vec::new();
    let mut decoded = vec![0f32; COUNT * FRAME];
    let mut original = Vec::new();
    let mut bytes = 0;
    let mut n = 0;
    let mut phase = 0f32;
    let mut timer = interval(PERIOD);
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    // Only synthetic audio is generated. Neither input nor output devices open.
    let stop = tokio::time::sleep(Duration::from_secs(15));
    tokio::pin!(stop);
    loop {
        tokio::select! {
            _=&mut stop=>break,
            _=timer.tick(),if n<COUNT=>{
                let mut frame=voice_frame(n,&mut phase);
                original.extend_from_slice(&frame);
                let start=Instant::now();
                if let Some(processor)=&mut processor {
                    processor.process(&mut frame,|| [0.;TICK]).unwrap();
                    dsp_time.push(start.elapsed());
                }
                let before_codec=Instant::now();
                let packet=mic.encode(&mut frame,true).unwrap().unwrap();
                encode.push(before_codec.elapsed());
                bytes+=packet.len();
                sent[n]=Some(start);
                assert!(tx.send_opus((n as u64+1)*STEP,packet,n+1==COUNT).unwrap());
                n+=1;
            }
            received=b.next()=>{
                if let Event::Audio{packet,via_udp}=received.unwrap() && packet.sender_session==source {
                    assert!(via_udp);
                    let i=(packet.frame_number/STEP-1)as usize;
                    let Some(when)=sent[i].take() else{continue};
                    trace.push((when,Instant::now(),packet.clone()));
                    let mut pcm=[0f32;FRAME];
                    let start=Instant::now();
                    assert_eq!(decoder.decode_float(&packet.opus_data,&mut pcm,false).unwrap(),FRAME);
                    decode.push(start.elapsed());
                    latency.push(when.elapsed());
                    decoded[i*FRAME..(i+1)*FRAME].copy_from_slice(&pcm);
                    if latency.len()==COUNT {break}
                }
            }
            _=tokio::time::sleep(Duration::from_millis(300)),if n==COUNT=>break,
        }
    }
    alice.logout().await.unwrap();
    bob.logout().await.unwrap();
    assert_eq!(n, COUNT);
    // Correlation is a synthetic signal regression guard, not a perceptual score.
    let lookahead = mic.lookahead().unwrap();
    let lag = if processed {
        delay_samples(&original, &decoded)
    } else {
        lookahead
    };
    let (mut ab, mut aa, mut bb) = (0f64, 0f64, 0f64);
    for (&a, &b) in original.iter().zip(decoded.iter().skip(lag)) {
        ab += f64::from(a * b);
        aa += f64::from(a * a);
        bb += f64::from(b * b);
    }
    let correlation = ab / (aa * bb).sqrt();
    eprintln!(
        "{} ms frames, {:.1} kbps payload, {}/{} UDP relayed, Opus lookahead {:.2} ms, correlation {:.3}",
        PERIOD.as_millis(),
        bytes as f32 / 1000.,
        latency.len(),
        n,
        lookahead as f32 / 48.,
        correlation
    );
    if processed {
        report("DSP CPU", &mut dsp_time);
        eprintln!(
            "DSP + filter + codec estimated shift: {:.2} ms",
            lag as f32 / 48.
        );
        assert!(lag < 2 * TICK);
    }
    report("encode", &mut encode);
    report("decode", &mut decode);
    report(
        if processed {
            "DSP + encode + relay + decode"
        } else {
            "encode + relay + decode"
        },
        &mut latency,
    );
    let first_sent = trace.iter().map(|t| t.0).min().unwrap();
    let mut drift = Vec::new();
    for (at, _, packet) in &trace {
        drift.push(
            at.duration_since(first_sent).as_secs_f64() * 1e3
                - (packet.frame_number - 1) as f64 * 10.,
        );
    }
    drift.sort_by(f64::total_cmp);
    eprintln!(
        "capture clock offset {:.2}..{:.2} ms",
        drift[0],
        drift[drift.len() - 1]
    );
    let coverage = [128, 256, 480, 512, 960].map(|callback| replay(&trace, callback, lag));
    assert!(coverage.iter().all(|&pct| pct >= 95.0));
    assert!(correlation > if processed { 0.80 } else { 0.92 });
    assert!(latency.len() * 100 >= COUNT * 99);
    assert!(latency[latency.len() * 99 / 100] < Duration::from_millis(30));
}

// No delay is injected into a real call. At each simulated callback the
// device consumes one block, then the worker fills toward its normal target.
// Use the received stream's exact pacing, including any local scheduling stalls.
fn replay(trace: &[(Instant, Instant, Audio)], callback: usize, signal_delay: usize) -> f64 {
    playout(trace, callback, signal_delay).0
}
fn playout(
    trace: &[(Instant, Instant, Audio)],
    callback: usize,
    signal_delay: usize,
) -> (f64, f64) {
    let start = trace.iter().map(|v| v.0).min().unwrap();
    let samples = |at: Instant| ((at - start).as_secs_f64() * RATE as f64).round() as usize;
    let mut sent = [0; COUNT];
    for &(when, _, ref packet) in trace {
        sent[(packet.frame_number / STEP - 1) as usize] = samples(when);
    }
    let target = playback_target(RATE as usize, callback);
    let mut queued = 0usize;
    let mut device = 0usize;
    let mut index = 0;
    let mut mixer = Mixer::default();
    let mut delay = Vec::new();
    let mut played = [false; COUNT];
    while index < trace.len() || !mixer.silent() {
        if index < trace.len() && samples(trace[index].1) < device {
            mixer.push(trace[index].2.clone());
            index += 1;
        } else {
            queued = queued.saturating_sub(callback);
            device += callback;
        }
        while queued < target && !mixer.silent() {
            mixer.mix_observed(|_, frame, offset| {
                let n = (frame / STEP - 1) as usize;
                assert!(!std::mem::replace(&mut played[n], true), "duplicate audio");
                let at = sent[n];
                let frames = (device + queued + offset - at) + FRAME + signal_delay;
                delay.push(Duration::from_secs_f64(frames as f64 / RATE as f64));
            });
            queued += TICK;
        }
        assert!(device < RATE as usize * 30);
    }
    let pct = delay.len() as f64 * 100.0 / trace.len() as f64;
    let window = 80.min(delay.len() / 3);
    let mean = |values: &[Duration]| {
        values.iter().sum::<Duration>().as_secs_f64() * 1000. / values.len() as f64
    };
    let excess = mean(&delay[delay.len() - window..]) - mean(&delay[..window]);
    report(
        &format!(
            "simulated playout ({} samples, {:.2}% original frames)",
            callback, pct
        ),
        &mut delay,
    );
    assert!(delay[delay.len() * 99 / 100] < Duration::from_millis(110));
    (pct, excess)
}

// Every 1.4 seconds the synthetic sender stalls for 10 ms and restarts its
// clock. An ordinary 1–6 ms jitter pattern must not turn that small offset
// into continuous discard of all later packets.
#[test]
fn playout_recovers_after_clock_steps() {
    let start = Instant::now();
    let mut mic = Microphone::new().unwrap();
    let mut trace = Vec::new();
    for i in 0..COUNT {
        let when = start + Duration::from_millis((i + i / 140) as u64 * 10);
        let received = when + Duration::from_micros(1000 + (i * 2371 % 5001) as u64);
        let audio = Audio {
            sender_session: 12,
            frame_number: i as u64 + 1,
            is_terminator: i == COUNT - 1,
            opus_data: mic.encode(&mut [0.12; FRAME], true).unwrap().unwrap(),
            ..Default::default()
        };
        trace.push((when, received, audio));
    }
    let coverage = [128, 256, 480, 512, 960].map(|n| replay(&trace, n, 120));
    assert!(coverage.iter().all(|&pct| pct >= 99.5));
}

// Staggered 2% wire loss, reordering, short stalls and a variable path.
// Only received originals count for coverage. PLC itself cannot meet the target.
#[test]
fn loss_and_reordering_do_not_grow_the_playout_queue() {
    let start = Instant::now();
    let mut mic = Microphone::new().unwrap();
    let mut trace = Vec::new();
    for i in 0..COUNT {
        let when = start + Duration::from_millis(i as u64 * 10);
        let jitter = (i * 6569 % 9001) as u64;
        let burst = match i % 197 {
            105..=108 => 31_000,
            110..=112 => 12_000,
            _ => 0,
        };
        let late = if i % 33 == 9 { 12_000 } else { 0 };
        let received = when + Duration::from_micros(7_000 + jitter + burst + late);
        let audio = Audio {
            sender_session: 23,
            frame_number: i as u64 + 1,
            is_terminator: i == COUNT - 1,
            opus_data: mic.encode(&mut [0.11; FRAME], true).unwrap().unwrap(),
            ..Default::default()
        };
        if i % 50 != 11 {
            trace.push((when, received, audio));
        }
    }
    trace.sort_by_key(|t| t.1);
    let coverage = [128, 256, 480, 512, 960].map(|n| replay(&trace, n, 120));
    assert!(coverage.iter().all(|&pct| pct >= 99.5));
}

// Four turns from one sender. The pause is long enough to release the
// decoder and is aligned to each simulated device clock. A fast start may
// only remove latency, never an original frame.
#[test]
fn short_pauses_keep_the_next_turn_responsive() {
    let start = Instant::now();
    let mut trace = Vec::new();
    let mut phase = 0.;
    for turn in 0..4 {
        let mut mic = Microphone::new().unwrap();
        for i in 0..160 {
            let when = start + Duration::from_millis((turn * 2400 + i * 10) as u64);
            let received = when + Duration::from_micros((2100 + i * 79 % 1400) as u64);
            trace.push((
                when,
                received,
                Audio {
                    sender_session: 33,
                    frame_number: (turn * 160 + i + 1) as u64,
                    opus_data: mic
                        .encode(&mut voice_frame(i, &mut phase), true)
                        .unwrap()
                        .unwrap(),
                    is_terminator: i == 159,
                    ..Default::default()
                },
            ));
        }
    }
    let results = [128, 256, 480, 512, 960].map(|n| playout(&trace, n, 120));
    eprintln!("last vs first turn (ms): {:?}", results.map(|r| r.1));
    assert!(results.iter().all(|&(coverage, _)| coverage == 100.));
    assert!(results.iter().all(|&(_, delta)| delta <= 0.01));
    assert!((results[2].1 + 10.).abs() < 0.01);
}

// An active conversation moves to a slower path and then back. Once
// arrivals return to normal the listener should not remain tens of
// milliseconds behind for the rest of the talkspurt.
#[test]
fn recovers_playout_delay_when_a_route_gets_fast_again() {
    let start = Instant::now();
    let mut mic = Microphone::new().unwrap();
    let mut trace = Vec::new();
    let mut phase = 0.;
    for i in 0..COUNT {
        let when = start + Duration::from_millis(10 * i as u64);
        let extra = match i {
            120..=169 => (i - 120) * 1000,
            170..=329 => 50_000,
            330..=379 => (380 - i) * 1000,
            _ => 0,
        };
        let received = when + Duration::from_micros((2800 + i * 1789 % 3501 + extra) as u64);
        trace.push((
            when,
            received,
            Audio {
                sender_session: 27,
                frame_number: i as u64 + 1,
                opus_data: mic
                    .encode(&mut voice_frame(i, &mut phase), true)
                    .unwrap()
                    .unwrap(),
                is_terminator: i + 1 == COUNT,
                ..Default::default()
            },
        ));
    }
    trace.sort_by_key(|item| item.1);
    let results = [128, 256, 480, 512, 960].map(|n| playout(&trace, n, 120));
    eprintln!(
        "excess delay after path recovery (ms): {:?}",
        results.map(|r| r.1)
    );
    assert!(results.iter().all(|&(pct, _)| pct >= 99.5));
    assert!(results.iter().all(|&(_, excess)| excess <= 10.));
}

// Worst case all active speakers share a clock, fall behind, and recover
// together. Include queue inserts, Opus decodes, mixing, the limiter and a
// local microphone with AEC, NS and Opus. No hardware callbacks or network.
#[test]
#[ignore = "run on an idle host with the release profile"]
fn mixing_budget() {
    let mut source = Microphone::new().unwrap();
    let mut phase = 0.;
    let packets = (0..COUNT)
        .map(|n| Audio {
            frame_number: n as u64 + 1,
            opus_data: source
                .encode(&mut voice_frame(n, &mut phase), true)
                .unwrap()
                .unwrap(),
            is_terminator: n + 1 == COUNT,
            ..Default::default()
        })
        .collect::<Vec<_>>();
    for count in [2, 8, 24] {
        let mut mixer = Mixer::default();
        let mut processor = Processor::new(true, true).unwrap();
        let mut mic = Microphone::new().unwrap();
        let mut work = Vec::new();
        let mut decoded = vec![0u64; count];
        let mut index = 0usize;
        for tick in 0..COUNT + 40 {
            let mut near = voice_frame(tick, &mut phase);
            // Lose no data. Deliver a burst after a four-tick scheduling gap.
            let due = if (118..122).contains(&tick) {
                118
            } else if tick < 285 {
                (tick + 1).min(118).max((tick + 1).saturating_sub(4))
            } else {
                tick + 1
            };
            let start = Instant::now();
            for packet in &packets[index..due.min(COUNT)] {
                for n in 0..count {
                    mixer.push(Audio {
                        sender_session: n as u32 + 1,
                        volume_adjustment: 0.3,
                        ..packet.clone()
                    })
                }
            }
            index = due.min(COUNT);
            let render = mixer.mix_observed(|sid, frame, _| {
                let last = &mut decoded[sid as usize - 1];
                assert_eq!(frame, *last + 1);
                *last = frame;
            });
            processor.process(&mut near, || render).unwrap();
            std::hint::black_box(mic.encode(&mut near, true).unwrap());
            work.push(start.elapsed());
            assert!(render.iter().all(|v| v.is_finite() && v.abs() <= 1.));
            if index == COUNT && mixer.silent() {
                break;
            }
        }
        assert!(decoded.iter().all(|&last| last == COUNT as u64));
        report(&format!("{count} talkers + local DSP/encode"), &mut work);
        assert!(work[work.len() * 99 / 100] < PERIOD);
    }
}
