//! Simulate two independent device clocks including capture packetization.
//! Start at the first sample of each 10 ms block, end when the matching
//! decoded PCM reaches the playout callback. These are software latency
//! components, not a wall-clock acoustic measurement. Processing time,
//! DSP group delay, encoder lookahead and hardware latencies are separate.
use super::signal;
use rble_core::{
    audio::{
        mixer::{Microphone, Mixer, TICK},
        playback_target, reorder_budget,
    },
    media::Audio,
};

const BLOCKS: usize = 3600;
const DEVICES: [(usize, usize); 9] = [
    (128, 128),
    (256, 480),
    (480, 480),
    (480, 512),
    (512, 480),
    (512, 512),
    (960, 480),
    (480, 960),
    (960, 960),
];
const SCALE: u64 = 1_000_000;
fn source(blocks: usize) -> Vec<Audio> {
    let mut phase = 0.;
    let mut mic = Microphone::new().unwrap();
    (0..blocks)
        .map(|i| Audio {
            sender_session: 77,
            frame_number: i as u64,
            is_terminator: i + 1 == blocks,
            opus_data: mic
                .encode(&mut signal::voice_frame(i, &mut phase), true)
                .unwrap()
                .unwrap(),
            ..Default::default()
        })
        .collect()
}

fn estimate(
    input: usize,
    output: usize,
    ppm: i32,
    path_ms: usize,
    packets: &[Audio],
    speakers: usize,
) -> (usize, u64, u64) {
    // In millionths of a 48 kHz sample. A slower input clock groups frames
    // differently from the receiver. A 20 ms callback releases two at once.
    let period = |s: usize| {
        SCALE
            .checked_add_signed(if s == 0 { ppm as i64 } else { -(ppm as i64) })
            .unwrap()
    };
    let source_time = |s: usize, i: usize| (i * TICK) as u64 * period(s);
    let mut arrivals = Vec::with_capacity(speakers * packets.len());
    for s in 0..speakers {
        for i in 0..packets.len() {
            let capture = (i + 1) * TICK;
            let ready = capture.next_multiple_of(input) as u64 * period(s);
            let transit = (path_ms * 48 + 96 + (i * 71 + s * 97) % 169) as u64 * SCALE; // 2–5.5 ms plus path offset
            arrivals.push((ready + transit, s, i));
        }
    }
    // Packets released in one period may arrive out of order.
    arrivals.sort_unstable();
    let target = playback_target(48_000, output);
    let mut arrival = 0;
    let mut device = 0;
    let mut next_fill = 0;
    let mut queued = 0usize;
    let mut mixer = Mixer::default();
    let mut latency = Vec::new();
    let mut seen = vec![vec![false; packets.len()]; speakers];
    while arrival < arrivals.len() || !mixer.silent() {
        let now;
        if arrival < arrivals.len() && arrivals[arrival].0 < next_fill {
            now = arrivals[arrival].0;
            let (_, s, i) = arrivals[arrival];
            let mut packet = packets[i].clone();
            packet.sender_session = s as u32 + 1;
            mixer.push(packet);
            arrival += 1;
        } else {
            now = next_fill;
            if now == device {
                queued = queued.saturating_sub(output);
                device += output as u64 * SCALE;
            }
        }
        next_fill = device;
        let grace = device - (output as u64) * SCALE
            + reorder_budget(48_000, output).as_micros() as u64 * 48_000;
        while queued < target && !mixer.silent() {
            if now < grace && mixer.pending_packet() {
                next_fill = grace;
                break;
            }
            mixer.mix_observed(|id, seq, offset| {
                let s = id as usize - 1;
                assert!(!std::mem::replace(&mut seen[s][seq as usize], true));
                let end = device + (queued + offset) as u64 * SCALE;
                latency.push((end - source_time(s, seq as usize)) / (SCALE * 48));
            });
            queued += TICK;
        }
        assert!(device < source_time(0, packets.len() + 100));
    }
    latency.sort_unstable();
    let total = latency.len();
    let p50 = latency[total / 2];
    let p99 = latency[total * 99 / 100];
    let counts = mixer.totals();
    assert_eq!(counts.received, total as u64);
    eprintln!(
        "{input:4} → {output:4} ({ppm:+4} ppm, path +{path_ms} ms) x{speakers}: {total}/{} originals, {p50} / {p99} ms p50 / p99, {} PLC, {} ms trimmed",
        packets.len() * speakers,
        counts.concealed,
        counts.shortened / 48
    );
    (total, counts.concealed, p99)
}

#[test]
#[ignore = "36 s per device pair, run in release mode"]
fn different_devices_and_independent_clocks() {
    let packets = source(BLOCKS);

    for (input, output) in DEVICES {
        for ppm in [0, -200, 200] {
            let (count, _, p99) = estimate(input, output, ppm, 0, &packets, 1);
            assert_eq!(count, BLOCKS);
            assert!(p99 <= if input.max(output) <= 512 { 50 } else { 70 });
        }
    }
}

#[test]
#[ignore = "sustained independent hardware clocks"]
fn sustained_duplex() {
    let packets = source(18_000);
    for (input, output) in DEVICES {
        // Fixed path offsets put packet pairs on opposite sides of
        // callback boundaries. Two speakers drift in opposite directions.
        for path_ms in [0, 5, 9] {
            for (ppm, speakers) in [(-200, 1), (200, 1), (200, 2)] {
                let (count, concealed, p99) =
                    estimate(input, output, ppm, path_ms, &packets, speakers);
                assert_eq!(
                    count,
                    packets.len() * speakers,
                    "dropped or repeated original"
                );
                assert!(concealed <= 8, "playout oscillation");
                let ceiling = if input.max(output) <= 512 { 70 } else { 85 };
                assert!(p99 <= ceiling + path_ms as u64, "unbounded device drift");
            }
        }
    }
}
