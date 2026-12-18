//! Time compression on a long-lived talkspurt, using only frames that
//! already arrived. Normal playout stays floating-point with no lookahead.
use super::mixer::{RATE, TICK};
use neteq::neteq::{
    accelerate::Accelerate, audio_multi_vector::AudioMultiVector,
    background_noise::BackgroundNoise, time_stretch::TimeStretchReturnCode,
};

pub const WINDOW: usize = TICK * 3;

// The WebRTC operation has no per-speaker history. Share its scratch space
// and allow at most one acceleration per mixer tick, even in a busy room.
pub struct CatchUp {
    algorithm: Accelerate,
    noise: BackgroundNoise,
    output: AudioMultiVector,
}
impl Default for CatchUp {
    fn default() -> Self {
        Self {
            algorithm: Accelerate::new(RATE as i32, 1),
            noise: BackgroundNoise::new(1),
            output: AudioMultiVector::new(1),
        }
    }
}
impl CatchUp {
    /// Overlap matching pitch periods. Leave the original PCM untouched
    /// if the waveform has no safe join (e.g. a consonant or transient).
    pub fn shorten(&mut self, block: &mut [f32]) -> usize {
        let mut samples = [0i16; WINDOW];
        for (pcm, s) in samples.iter_mut().zip(block.iter()) {
            *pcm = (s * 32768.).round() as i16;
        }
        self.output.clear();
        let mut removed = 0;
        let status = self.algorithm.process(
            &samples,
            WINDOW,
            false,
            &mut self.output,
            &mut removed,
            &self.noise,
        );
        if !matches!(
            status,
            TimeStretchReturnCode::Success | TimeStretchReturnCode::SuccessLowEnergy
        ) || removed == 0
            || removed > TICK
            || self.output.size() != WINDOW - removed
        {
            return 0;
        }
        let n = self.output.read_interleaved(WINDOW - removed, &mut samples);
        for (pcm, s) in block.iter_mut().zip(&samples[..n]) {
            *pcm = f32::from(*s) / 32768.;
        }
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn periodic_voice_keeps_pitch_and_has_no_join_click() {
        let mut adjust = CatchUp::default();
        for hz in [120., 160., 200., 250., 300.] {
            let step = std::f32::consts::TAU * hz / RATE as f32;
            let mut block: [f32; WINDOW] =
                std::array::from_fn(|i| 0.45 * (step * i as f32 + 0.2).sin());
            let removed = adjust.shorten(&mut block);
            let played = &block[..WINDOW - removed];
            let cycles = removed as f32 * hz / RATE as f32;
            let jump = played
                .windows(2)
                .map(|s| (s[1] - s[0]).abs())
                .fold(0., f32::max);
            eprintln!(
                "{hz} Hz: removed {removed} samples ({cycles:.2} cycles), largest step {jump:.4}"
            );
            assert!(removed > 0 && (cycles - cycles.round()).abs() < 0.08);
            assert!(jump < 0.45 * step * 1.15);
            let power = played.iter().map(|s| s * s).sum::<f32>() / played.len() as f32;
            assert!((0.09..0.115).contains(&power));
        }
    }
    #[test]
    fn uncorrelated_transients_are_left_intact() {
        use rand::{Rng, SeedableRng};
        let mut rng = rand::rngs::StdRng::seed_from_u64(45);
        let mut adjust = CatchUp::default();
        for _ in 0..10 {
            let mut block: [f32; WINDOW] = std::array::from_fn(|_| rng.gen_range(-0.45..0.45));
            let old = block;
            assert_eq!(adjust.shorten(&mut block), 0);
            assert_eq!(old, block);
        }
    }
}
