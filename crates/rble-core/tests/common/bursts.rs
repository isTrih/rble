//! Deliberately interrupt delivery, then count late originals separately
//! from losses and PLC. Each path uses the same eight-second input.
use super::{
    Audio, CALLBACKS, COUNT, Duration, FRAME, Instant, Microphone, PLAYOUT_LIMIT, Processor, RATE,
    TICK, delay_samples, simulate, voice_frame,
};
use opus::{Channels, Decoder};
use rble_core::audio::reorder_budget;

const MS: u64 = 1_000_000; // All delivery times below are in nanoseconds.

// Same synthetic double talk as the relay test. The return path is on time.
fn packets() -> (Vec<Audio>, usize) {
    let mut mic = Microphone::new().unwrap();
    let mut far = Microphone::new().unwrap();
    let mut remote = Decoder::new(RATE, Channels::Mono).unwrap();
    let mut local = Decoder::new(RATE, Channels::Mono).unwrap();
    let mut speaker = vec![[0.; TICK]; COUNT + 2];
    let mut dsp = Processor::new(true, true).unwrap();
    let (mut phase, mut far_phase) = (0., 0.);
    let mut original = Vec::with_capacity(COUNT * FRAME);
    let mut decoded = vec![0.; COUNT * FRAME];
    let mut data = Vec::with_capacity(COUNT);
    for i in 0..COUNT {
        let mut frame = voice_frame(i, &mut phase);
        original.extend_from_slice(&frame);
        let mut reference = voice_frame(i + 237, &mut far_phase);
        let packet = far.encode(&mut reference, true).unwrap().unwrap();
        remote
            .decode_float(&packet, &mut speaker[i + 2], false)
            .unwrap();
        if i >= 6 {
            for (s, echo) in frame.iter_mut().zip(speaker[i - 6]) {
                *s += 0.18 * echo;
            }
        }
        dsp.process(&mut frame, || speaker[i]).unwrap();
        let opus_data = mic.encode(&mut frame, true).unwrap().unwrap();
        local
            .decode_float(&opus_data, &mut decoded[i * FRAME..(i + 1) * FRAME], false)
            .unwrap();
        data.push(Audio {
            sender_session: 1,
            frame_number: i as u64 + 1,
            opus_data,
            is_terminator: i + 1 == COUNT,
            ..Audio::default()
        });
    }
    (data, delay_samples(&original, &decoded))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Path {
    Burst,
    Repeat,
    Capture,
    Detour,
    Loss,
    Reorder,
}

fn arrivals(data: &[Audio], path: Path, at: u64, gap_ms: u64) -> Vec<(Instant, Instant, Audio)> {
    let start = Instant::now();
    let mut trace = Vec::with_capacity(data.len());
    let mut last = 0;
    for (i, packet) in data.iter().enumerate() {
        let i = i as u64;
        let mut sent = i * 10 * MS;
        // Repeatable 1.5–9.7 ms jitter across both sides of callback boundaries.
        let jitter = 1_500_000 + (i * 1_949_823 + at * 223_891 + gap_ms * 32_591) % 8_200_000;
        if path == Path::Capture && i > at {
            sent += (gap_ms + 1) / 3 * MS;
        }
        let mut receipt = sent + jitter;
        if let Some(n) = i.checked_sub(at) {
            receipt = receipt.max((at * 10 + gap_ms) * MS);
            match path {
                Path::Repeat if n >= 10 => receipt = receipt.max(((at + 10) * 10 + gap_ms) * MS),
                Path::Detour if n < 72 => {
                    receipt = receipt.max(sent + jitter + ((72 - n) * gap_ms * MS + 36) / 72)
                }
                Path::Loss if n % 43 == 8 => continue,
                Path::Reorder if n % 23 == 12 => receipt += 21 * MS,
                _ => {}
            }
        }
        if path != Path::Reorder {
            receipt = receipt.max(last + 15_000);
        }
        last = receipt;
        trace.push((
            start + Duration::from_nanos(sent),
            start + Duration::from_nanos(receipt),
            packet.clone(),
        ));
    }
    trace.sort_by_key(|p| p.1);
    trace
}

#[test]
#[ignore = "release profile, controlled outage and recovery comparison"]
fn interrupted_playout() {
    let (data, shift) = packets();
    for path in [
        Path::Burst,
        Path::Repeat,
        Path::Capture,
        Path::Detour,
        Path::Loss,
        Path::Reorder,
    ] {
        let (mut count, mut received, mut missing, mut concealed, mut slow) = (0, 0, 0, 0, 0);
        for ms in [44, 56, 68, 80, 92, 104] {
            for at in [74, 121, 244, 345, 426, 519, 610, 685] {
                let trace = arrivals(&data, path, at, ms);
                // Keep all strict clocks, then repeat the longest period with
                // the reorder grace of a warmed, stable output device.
                for (i, callback) in CALLBACKS.into_iter().chain([960]).enumerate() {
                    let grace = if i == CALLBACKS.len() {
                        reorder_budget(RATE as usize, callback)
                    } else {
                        Duration::ZERO
                    };
                    let (delay, totals) = simulate(&trace, callback, shift, grace);
                    count += 1;
                    let skipped = trace.len() - delay.len();
                    let required = if path == Path::Reorder { 980 } else { 995 };
                    assert!(
                        delay.len() * 1000 >= trace.len() * required,
                        "{path:?}, gap {ms} ms at {at}, callback {callback}, skipped {skipped}"
                    );
                    received += delay.len();
                    missing += skipped;
                    concealed += totals.concealed;
                    slow += delay.iter().filter(|&&d| d >= PLAYOUT_LIMIT).count();
                }
            }
        }
        eprintln!(
            "Interrupted {path:?} cases={count} original={received} skipped={missing} concealed={concealed} slow={slow}"
        );
    }
}
