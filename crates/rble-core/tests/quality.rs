//! Local synthetic and optional 48 kHz mono speech regression probes. No
//! recording, network, speakers, microphone or raw audio output is involved.
#![cfg(feature = "audio")]
#[path = "common/signal.rs"]
mod signal;
use opus::{Channels, Decoder};
use rble_core::audio::{
    Processor,
    mixer::{FRAME, Microphone, RATE},
};
use signal::{delay_samples, voice_frame};

fn inspect(input: &[f32], denoise: bool, echo: bool) -> (f64, f64, usize) {
    let mut processor = Processor::new(denoise, echo);
    let mut codec = Microphone::new().unwrap();
    let mut decoder = Decoder::new(RATE, Channels::Mono).unwrap();
    let mut output = Vec::with_capacity(input.len());
    for mut frame in input.as_chunks::<FRAME>().0.iter().copied() {
        if let Some(dsp) = &mut processor {
            dsp.process(&mut frame, || [0.; FRAME]).unwrap();
        }
        let packet = codec.encode(&mut frame, true).unwrap().unwrap();
        assert_eq!(
            decoder.decode_float(&packet, &mut frame, false).unwrap(),
            FRAME
        );
        output.extend_from_slice(&frame);
    }
    let lag = delay_samples(input, &output);
    let (mut before, mut after, mut cross) = (0f64, 0f64, 0f64);
    for (&a, &b) in input.iter().zip(&output[lag..]) {
        before += f64::from(a * a);
        after += f64::from(b * b);
        cross += f64::from(a * b);
    }
    let coeff = cross / (before * after).sqrt();
    let change = 10. * (after / before).log10();
    eprintln!(
        "NS {denoise:5} AEC {echo:5} shift {:5.2} ms  amplitude {change:5.2} dB  waveform correlation {coeff:.3}",
        lag as f32 / 48.
    );
    (coeff, change, lag)
}
#[test]
#[ignore = "offline quality probes, run with --release"]
fn local_quality() {
    let mut phase = 0.;
    let synthetic: Vec<_> = (0..800).flat_map(|n| voice_frame(n, &mut phase)).collect();
    let mut probes = vec![("harmonic sweep", synthetic)];
    if let Some(path) = std::env::var_os("RBLE_TEST_SPEECH") {
        let bytes = std::fs::read(path).unwrap();
        let speech: Vec<_> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .take(FRAME * 800)
            .map(|&s| f32::from_le_bytes(s))
            .collect();
        assert!(speech.len() >= FRAME * 100);
        probes.push(("local speech fixture", speech));
    }
    for (label, input) in probes {
        eprintln!("{label}");
        for (denoise, echo) in [(false, false), (true, false), (false, true), (true, true)] {
            let (score, change, lag) = inspect(&input, denoise, echo);
            assert!(score > 0.80, "phase or fidelity regression");
            assert!((-4.0..=1.0).contains(&change), "unexpected speech level");
            assert!(
                lag <= FRAME,
                "more than 10 ms signal delay with silent output"
            );
        }
    }
}

// Simulated simultaneous talkers. Evaluate the local voice against what
// actually comes out of the remote Opus decoder, not just DSP input levels.
// Include fractional-frame delays, an early reflection, and near-end pauses.
#[test]
#[ignore = "offline double-talk probe, run with --release"]
fn simultaneous_talkers() {
    use rand::{Rng, SeedableRng};
    let mut rng = rand::rngs::StdRng::seed_from_u64(54);
    let mut sample = 0.;
    let far: Vec<f32> = (0..1200 * FRAME)
        .map(|i| {
            sample = sample * 0.94 + rng.gen_range(-0.097..0.097);
            sample * (0.72 + 0.26 * (i as f32 * 0.00093).sin())
        })
        .collect();
    for delay in [35, 85, 145] {
        let mut dsp = Processor::new(true, true).unwrap();
        let mut mic = Microphone::new().unwrap();
        let mut decoder = Decoder::new(RATE, Channels::Mono).unwrap();
        let mut near = Vec::with_capacity(far.len());
        let mut out = Vec::with_capacity(far.len());
        let mut phase = 0.;
        let (mut before, mut after) = (0f64, 0f64);
        for (n, render) in far.as_chunks::<FRAME>().0.iter().enumerate() {
            let local = if (400..900).contains(&n) {
                voice_frame(n, &mut phase)
            } else {
                [0.; FRAME]
            };
            near.extend_from_slice(&local);
            let mut frame = std::array::from_fn(|k| {
                let old = |samples| (n * FRAME + k).checked_sub(samples).map_or(0., |j| far[j]);
                let lag = delay * 48 + 13;
                local[k] + 0.56 * old(lag) + 0.16 * old(lag + 823)
            });
            let echo_only = (250..390).contains(&n) || (990..1200).contains(&n);
            if echo_only {
                before += frame.iter().map(|v| f64::from(v * v)).sum::<f64>();
            }
            dsp.process(&mut frame, || *render).unwrap();
            let data = mic.encode(&mut frame, true).unwrap().unwrap();
            assert_eq!(
                decoder.decode_float(&data, &mut frame, false).unwrap(),
                FRAME
            );
            assert!(frame.iter().all(|v| v.is_finite()));
            if echo_only {
                after += frame.iter().map(|v| f64::from(v * v)).sum::<f64>();
            }
            out.extend_from_slice(&frame);
        }
        let lag = delay_samples(
            &near[400 * FRAME..900 * FRAME],
            &out[400 * FRAME..900 * FRAME],
        );
        let (mut aa, mut bb, mut ab) = (0., 0., 0.);
        for i in 425 * FRAME..895 * FRAME {
            aa += f64::from(near[i] * near[i]);
            bb += f64::from(out[i + lag] * out[i + lag]);
            ab += f64::from(near[i] * out[i + lag]);
        }
        let level = 10. * (bb / aa).log10();
        let correlation = ab / (aa * bb).sqrt();
        let echo = 10. * (after.max(1e-20) / before).log10();
        eprintln!(
            "Double talk at {delay} ms + reflection: local {level:.2} dB, correlation {correlation:.3}, echo only {echo:.1} dB, shift {:.2} ms",
            lag as f32 / 48.
        );
        assert!(echo < -20.0);
        assert!(lag < 2 * FRAME);
        assert!(correlation > 0.80);
        assert!((-4.0..=1.0).contains(&level));
    }
}
