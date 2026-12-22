//! WebRTC AEC3 and noise suppression on the voice worker, in native 10 ms
//! frames. Render references come from the samples the output callback played.
use super::{
    hum::Hum,
    mixer::{FRAME, RATE, TICK},
};
use crate::{Error, Result};
use sonora::{
    AudioProcessing, Config, StreamConfig,
    config::EchoCanceller,
    three_band_filter_bank::{NUM_BANDS, SPLIT_BAND_SIZE, ThreeBandFilterBank},
};
use sonora_ns::noise_suppressor::NoiseSuppressor;

use sonora_common_audio::cascaded_biquad_filter::{BiQuadCoefficients, CascadedBiQuadFilter};

/// Fourth-order Butterworth high-pass for steady fan and microphone rumble.
/// One in-place cascade per direction, independent of the number of speakers.
/// The existing DC blocker remains in the microphone when this is switched off.
pub(super) struct LowCut {
    hum: Hum,
    filter: CascadedBiQuadFilter,
    active: bool,
}
impl LowCut {
    pub(super) fn new() -> Self {
        let (sin, cos) = (std::f64::consts::TAU * 105. / f64::from(RATE)).sin_cos();
        let sections = [0.541_196_100_146, 1.306_562_964_876].map(|q| {
            let alpha = sin / (2. * q);
            let inv = 1. / (1. + alpha);
            let b = ((1. + cos) * 0.5 * inv) as f32;
            BiQuadCoefficients {
                b: [b, -2. * b, b],
                a: [(-2. * cos * inv) as f32, ((1. - alpha) * inv) as f32],
            }
        });
        Self {
            hum: Hum::new(),
            filter: CascadedBiQuadFilter::new(&sections),
            active: false,
        }
    }
    pub(super) fn reset(&mut self) {
        if self.active {
            self.hum.reset();
            self.filter.reset();
            self.active = false;
        }
    }
    pub(super) fn apply(&mut self, frame: &mut [f32; TICK], enabled: bool, denoised: bool) {
        // The capture suppressor already removed hum before splitting bands.
        if enabled && !denoised {
            self.hum.process(frame);
        }
        if enabled == self.active {
            if enabled {
                self.filter.process_in_place(frame);
                for v in frame {
                    *v = v.clamp(-1., 1.);
                }
            }
            return;
        }
        // Blend only on the transition, without waiting for another tick.
        let dry = *frame;
        self.filter.process_in_place(frame);
        for (i, (v, original)) in frame.iter_mut().zip(dry).enumerate() {
            let t = (i + 1) as f32 / TICK as f32;
            let wet = if enabled { t } else { 1. - t };
            *v = (original + wet * (*v - original)).clamp(-1., 1.);
        }
        if enabled {
            self.active = true;
        } else {
            self.reset();
        }
    }
}

/// Stateful 48 kHz mono DSP. Supply the actual rendered samples as the
/// echo reference, one 10 ms block for each capture block.
pub struct Processor {
    echo: Option<Echo>,
    noise: Option<(Hum, ThreeBandFilterBank, NoiseSuppressor)>,
}
// AEC3 adds roughly 9 ms of signal delay even with a digitally silent
// reference. Keep its allocation warm, but bypass it for one-way speech.
// Never switch it off during a word or a gap in received packets.
struct Echo {
    filter: AudioProcessing,
    remaining: u8,
    primed: bool,
}
impl Echo {
    fn process(&mut self, frame: &mut [f32; TICK], render: [f32; TICK]) -> Result<()> {
        let active = self.remaining > 0;
        if render.iter().any(|&v| v != 0.) {
            // Allow a full second of render silence for device and room tails.
            self.remaining = 101;
        } else if !active {
            return Ok(());
        } else if self.remaining > 1 {
            self.remaining -= 1;
        }
        let mut dest = [0.; TICK];
        self.filter
            .process_render_f32(&[&render], &mut [&mut dest])
            .map_err(|_| Error::Codec)?;
        self.filter
            .process_capture_f32(&[frame], &mut [&mut dest])
            .map_err(|_| Error::Codec)?;

        if !active {
            // Discard startup padding. The existing near-end speaker must
            // keep their first consonant when someone else starts talking.
            self.primed = true;
            return Ok(());
        }
        let idle = self.remaining == 1 && frame.iter().chain(&dest).all(|s| s.abs() < 0.003);
        if self.primed || idle {
            // Crossfade over one tick. Never splice signals with different
            // phase at a frame boundary, or wait for future capture data.
            for (i, (sample, filtered)) in frame.iter_mut().zip(dest).enumerate() {
                let fraction = (i + 1) as f32 / TICK as f32;
                let wet = if idle { 1. - fraction } else { fraction };
                *sample += wet * (filtered - *sample);
            }
            self.primed = false;
            if idle {
                self.remaining = 0;
            }
        } else {
            *frame = dest;
        }
        Ok(())
    }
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
            let filter = AudioProcessing::builder()
                .config(Config {
                    echo_canceller: Some(EchoCanceller {
                        enforce_high_pass_filtering: false,
                        ..Default::default()
                    }),
                    ..Default::default()
                })
                .capture_config(stream)
                .render_config(stream)
                .build();
            Echo {
                filter,
                remaining: 0,
                primed: false,
            }
        });
        let noise = denoise.then(|| {
            (
                Hum::new(),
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
            echo.process(frame, reference())?;
        }
        if let Some((hum, bank, noise)) = &mut self.noise {
            // Keep the echo reference intact. Track the buzz before WebRTC
            // can change its relative phase and amplitude across bands.
            hum.process(frame);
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
    fn silent_render_bypasses_echo_without_cutting_a_word_or_its_tail() {
        let mut dsp = Processor::new(false, true).unwrap();
        let tone = |n: usize| {
            std::array::from_fn(|i| {
                0.15 * ((n * FRAME + i) as f32 * std::f32::consts::TAU * 173.0 / RATE as f32).sin()
            })
        };
        for n in 0..20 {
            let mut frame = tone(n);
            dsp.process(&mut frame, || [0.; TICK]).unwrap();
            assert_eq!(frame, tone(n));
        }
        let mut previous = tone(19)[TICK - 1];
        let mut peak_step = 0f32;
        let mut min_power = f32::INFINITY;
        for n in 20..150 {
            let mut frame = tone(n);
            let render = if n == 20 { [0.005; TICK] } else { [0.; TICK] };
            dsp.process(&mut frame, || render).unwrap();
            for sample in frame {
                peak_step = peak_step.max((sample - previous).abs());
                previous = sample;
            }
            min_power = min_power.min(frame.iter().map(|s| s * s).sum::<f32>() / TICK as f32);
            assert!(dsp.echo.as_ref().unwrap().remaining > 0);
        }
        eprintln!("Transition max step {peak_step:.5}, minimum frame power {min_power:.5}");
        assert!(peak_step < 0.02 && min_power > 0.002);
        for _ in 0..20 {
            dsp.process(&mut [0.; TICK], || [0.; TICK]).unwrap();
        }
        assert_eq!(dsp.echo.as_ref().unwrap().remaining, 0);
        let mut next = tone(0);
        dsp.process(&mut next, || [0.; TICK]).unwrap();
        assert_eq!(next, tone(0));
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
