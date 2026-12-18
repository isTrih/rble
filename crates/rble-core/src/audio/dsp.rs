//! WebRTC AEC3 and noise suppression on the voice worker, in native 10 ms
//! frames. Render references come from the samples the output callback played.
use super::mixer::{FRAME, RATE, TICK};
use crate::{Error, Result};
use sonora::{
    AudioProcessing, Config, StreamConfig,
    config::EchoCanceller,
    three_band_filter_bank::{NUM_BANDS, SPLIT_BAND_SIZE, ThreeBandFilterBank},
};
use sonora_ns::noise_suppressor::NoiseSuppressor;

/// Stateful 48 kHz mono DSP. Supply the actual rendered samples as the
/// echo reference, one 10 ms block for each capture block.
pub struct Processor {
    echo: Option<AudioProcessing>,
    noise: Option<(ThreeBandFilterBank, NoiseSuppressor)>,
}
impl Processor {
    pub fn new(denoise: bool, echo: bool) -> Option<Self> {
        if !echo && !denoise {
            return None;
        }
        // Microphone already filters DC before voice activity detection.
        // The combined Sonora preset forces an additional steep high-pass
        // whenever NS is enabled. Use its standalone three-band NS instead.
        let echo = echo.then(|| {
            let stream = StreamConfig::new(RATE, 1);
            AudioProcessing::builder()
                .config(Config {
                    echo_canceller: Some(EchoCanceller {
                        enforce_high_pass_filtering: false,
                        ..Default::default()
                    }),
                    ..Default::default()
                })
                .capture_config(stream)
                .render_config(stream)
                .build()
        });
        let noise = denoise.then(|| {
            (
                ThreeBandFilterBank::new(),
                NoiseSuppressor::new_with_bands(Default::default(), NUM_BANDS),
            )
        });
        Some(Self { echo, noise })
    }
    pub fn process(
        &mut self,
        frame: &mut [f32; FRAME],
        mut reference: impl FnMut() -> [f32; TICK],
    ) -> Result<()> {
        for sample in frame.iter_mut() {
            *sample = if sample.is_finite() {
                sample.clamp(-1.0, 1.0)
            } else {
                0.0
            };
        }
        if let Some(echo) = &mut self.echo {
            let mut dest = [0.0; TICK];
            let render = reference();
            echo.process_render_f32(&[&render], &mut [&mut dest])
                .map_err(|_| Error::Codec)?;
            echo.process_capture_f32(&[frame], &mut [&mut dest])
                .map_err(|_| Error::Codec)?;
            frame.copy_from_slice(&dest);
        }
        if let Some((bank, noise)) = &mut self.noise {
            // The lower level WebRTC NS API works in signed PCM16 units.
            const SCALE: f32 = 32768.;
            let mut bands = [[0.; SPLIT_BAND_SIZE]; NUM_BANDS];
            let pcm = frame.map(|sample| sample * SCALE);
            bank.analysis(&pcm, &mut bands);
            noise.analyze(&bands[0]);
            noise.process(&mut bands[0]);
            let gain = noise.upper_band_gain();
            for (index, band) in bands[1..].iter_mut().enumerate() {
                noise.process_upper_band(band, index, gain);
                NoiseSuppressor::clamp_frame(band);
            }
            bank.synthesis(&bands, frame);
            for sample in frame {
                *sample = (*sample / SCALE).clamp(-1., 1.);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{Rng, SeedableRng};
    use std::{collections::VecDeque, time::Instant};

    fn db(after: f64, before: f64) -> f64 {
        10.0 * (after.max(1e-20) / before).log10()
    }
    #[test]
    fn suppression_reduces_stationary_noise() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(23);
        let mut dsp = Processor::new(true, false).unwrap();
        let mut before = 0f64;
        let mut after = 0f64;
        for n in 0..240 {
            let mut frame: [f32; FRAME] = std::array::from_fn(|_| rng.gen_range(-0.025..0.025));
            if n >= 160 {
                before += frame.iter().map(|x| (x * x) as f64).sum::<f64>();
            }
            dsp.process(&mut frame, || panic!("no echo tap needed"))
                .unwrap();
            if n >= 160 {
                after += frame.iter().map(|x| (x * x) as f64).sum::<f64>();
            }
        }
        let noise = db(after, before);
        eprintln!("Stationary noise change {noise:.2} dB");
        assert!(noise.is_finite() && noise < -4.0 && after > 0.0);
        assert!(Processor::new(false, false).is_none());
    }

    #[test]
    fn aec_tracks_a_delayed_loudspeaker_without_muting_local_speech() {
        let mut dsp = Processor::new(false, true).unwrap();
        let mut rng = rand::rngs::StdRng::seed_from_u64(41);
        let mut delay = VecDeque::from([[0.0; FRAME]; 6]);
        let (mut before, mut after, mut local) = (0.0, 0.0, 0.0);
        let mut sample = 0.0;
        let now = Instant::now();
        for n in 0..800 {
            let far: [f32; FRAME] = std::array::from_fn(|_| {
                sample = sample * 0.93 + rng.gen_range(-0.075..0.075);
                if n < 620 { sample } else { 0.0 }
            });
            let mut captured = delay.pop_front().unwrap().map(|x| x * 0.5);
            delay.push_back(far);
            if n >= 640 {
                for (i, s) in captured.iter_mut().enumerate() {
                    *s += 0.14 * (i as f32 * std::f32::consts::TAU * 350.0 / RATE as f32).sin();
                }
            }
            if (400..600).contains(&n) {
                before += captured.iter().map(|x| (x * x) as f64).sum::<f64>();
            }
            dsp.process(&mut captured, || far).unwrap();
            assert!(captured.iter().all(|x| x.is_finite()));
            let power = captured.iter().map(|x| (x * x) as f64).sum::<f64>();
            if (400..600).contains(&n) {
                after += power;
            }
            if n >= 720 {
                local += power
            }
        }
        let echo = db(after, before);
        eprintln!(
            "Delayed echo change {echo:.2} dB · elapsed {:?} for 8s of audio",
            now.elapsed()
        );
        assert!(echo < -6.0);
        assert!(local > 0.001 * 80.0 * FRAME as f64);
    }
}
