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
const SCALE: u64 = 1_000_000;
fn source() -> Vec<Audio> {
    let mut phase = 0.;
    let mut mic = Microphone::new().unwrap();
    (0..BLOCKS)
        .map(|i| Audio {
            sender_session: 77,
            frame_number: i as u64,
            is_terminator: i + 1 == BLOCKS,
            opus_data: mic
                .encode(&mut signal::voice_frame(i, &mut phase), true)
                .unwrap()
                .unwrap(),
            ..Default::default()
        })
        .collect()
}

fn estimate(input: usize, output: usize, ppm: i32, packets: &[Audio]) -> (usize, u64, u64) {
    // In millionths of a 48 kHz sample. A slower input clock groups frames
    // differently from the receiver. A 20 ms callback releases two at once.
    let period = SCALE.checked_add_signed(ppm as i64).unwrap();
    let source_time = |i: usize| (i * TICK) as u64 * period;
    let arrivals = (0..packets.len()).map(|i| {
        let capture = (i + 1) * TICK;
        let ready = capture.next_multiple_of(input) as u64 * period;
        let transit = (96 + (i * 71) % 169) as u64 * SCALE; // 2–5.5 ms
        (ready + transit, i)
    });
    // Packets released in one period may arrive out of order.
    let mut arrivals = arrivals.collect::<Vec<_>>();
    arrivals.sort_unstable();
    let target = playback_target(48_000, output);
    let mut arrival = 0;
    let mut device = 0;
    let mut next_fill = 0;
    let mut queued = 0usize;
    let mut mixer = Mixer::default();
    let mut latency = Vec::new();
    let mut seen = vec![false; packets.len()];
    while arrival < packets.len() || !mixer.silent() {
        let now;
        if arrival < packets.len() && arrivals[arrival].0 < next_fill {
            now = arrivals[arrival].0;
            mixer.push(packets[arrivals[arrival].1].clone());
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
            mixer.mix_observed(|_, seq, offset| {
                assert!(!std::mem::replace(&mut seen[seq as usize], true));
                let end = device + (queued + offset) as u64 * SCALE;
                latency.push((end - source_time(seq as usize)) / (SCALE * 48));
            });
            queued += TICK;
        }
        assert!(device < source_time(BLOCKS + 100));
    }
    latency.sort_unstable();
    let total = latency.len();
    let p50 = latency[total / 2];
    let p99 = latency[total * 99 / 100];
    eprintln!(
        "{input:4} → {output:4} ({ppm:+4} ppm): {total}/{BLOCKS} originals, {p50} / {p99} ms p50 / p99"
    );
    (total, p50, p99)
}

#[test]
#[ignore = "36 s per device pair, run in release mode"]
fn different_devices_and_independent_clocks() {
    let packets = source();

    for (input, output) in [
        (128, 128),
        (256, 480),
        (480, 480),
        (480, 512),
        (512, 480),
        (512, 512),
        (960, 480),
        (480, 960),
        (960, 960),
    ] {
        for ppm in [0, -200, 200] {
            let (count, _, p99) = estimate(input, output, ppm, &packets);
            assert_eq!(count, BLOCKS);
            assert!(p99 <= if input.max(output) <= 512 { 50 } else { 70 });
        }
    }
}
