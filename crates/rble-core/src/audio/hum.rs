//! Cancel a coherent 50 Hz buzz without notching the same notes out of speech.
//! At 48 kHz every odd multiple of 50 Hz reverses phase after one 10 ms tick.
//! Its sine/cosine pairs are orthogonal on that tick. Compare adjacent ticks,
//! never queue the next one or retain the speaker's PCM.
use super::mixer::{RATE, TICK};
use std::sync::LazyLock;

const LINES: usize = 9; // 50, 150, ... 850 Hz
type Spectrum = [f32; 2 * LINES];
const ZERO: Spectrum = [0.; 2 * LINES];
const _: () = assert!(100 * TICK == RATE as usize);

static BASIS: LazyLock<[Spectrum; TICK]> = LazyLock::new(|| {
    std::array::from_fn(|n| {
        let mut row = ZERO;
        for (i, pair) in row.chunks_exact_mut(2).enumerate() {
            let angle = std::f64::consts::PI * ((2 * i + 1) * n) as f64 / TICK as f64;
            let (s, c) = angle.sin_cos();
            pair.copy_from_slice(&[s as f32, c as f32]);
        }
        row
    })
});

fn dot(a: &Spectrum, b: &Spectrum) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

// A short window can spread a single note across several apparent lines.
// For a sinusoid, x(t-d) + x(t+d) is exactly proportional to x(t).
// Check this only at ambiguous onsets and cuts, using samples in this tick.
fn single_tone(frame: &[f32; TICK]) -> bool {
    const D: usize = TICK / 40;
    let (mut a, mut b, mut ab) = (0., 0., 0.);
    for i in D..TICK - D {
        let x = frame[i];
        let y = frame[i - D] + frame[i + D];
        a += x * x;
        b += y * y;
        ab += x * y;
    }
    ab * ab > 0.998 * a * b
}

#[derive(Default)]
pub(super) struct Hum {
    previous: Spectrum,
    power: f32,
    model: Spectrum,
    reduced: f32,
    last_cancel: f32,
    hold: u8,
    quiet_power: f32,
    edge_ticks: u8,
}

impl Hum {
    pub(super) fn new() -> Self {
        // Initialize the shared table on worker creation, outside processing.
        LazyLock::force(&BASIS);
        Self::default()
    }

    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    fn release(&mut self) {
        self.model = ZERO;
        self.last_cancel = 0.;
        self.reduced = 0.;
        self.hold = 0;
    }

    pub(super) fn process(&mut self, frame: &mut [f32; TICK]) {
        let power = frame.iter().map(|x| x * x).sum::<f32>() * (2. / TICK as f32);
        if !power.is_finite() || power < 2e-10 {
            self.reset();
            return;
        }
        let basis = &*BASIS;
        let mut now = ZERO;
        for (&sample, row) in frame.iter().zip(basis) {
            let scaled = sample * (2. / TICK as f32);
            for (v, weight) in now.iter_mut().zip(row) {
                *v += scaled * weight;
            }
        }

        // Multiple strong, phase-aligned lines *between* 150 and 650 Hz
        // distinguish this pattern from a low voice, a note or a single beep.
        let scale = (self.power + power) * 0.5;
        let aligned = dot(&now, &self.previous);
        let levels: [f32; LINES] =
            std::array::from_fn(|i| now[2 * i] * now[2 * i] + now[2 * i + 1] * now[2 * i + 1]);
        let distributed = levels.iter().all(|p| *p < 0.52 * power);
        let fraction = levels.iter().sum::<f32>() / power;
        let matched = distributed
            && aligned > 0.78 * scale
            && (1..=6)
                .filter(|i| {
                    let k = 2 * i;
                    now[k] * self.previous[k] + now[k + 1] * self.previous[k + 1] > 0.018 * scale
                })
                .count()
                >= 4;

        let start = self.power == 0.;
        self.previous = now.map(|v| -v);
        self.power = power;
        // At a cut, phase can't be compared. Only soften a quiet, wide
        // harmonic onset or up to three ticks at the learned noise floor.
        let near_floor = self.edge_ticks > 0 && power < 4. * self.quiet_power;
        let onset = start
            && levels[1].max(levels[2]) > 0.10 * power
            && levels[4..=6].iter().any(|p| *p > 0.08 * power)
            && levels[1..=6].iter().filter(|p| **p > 0.014 * power).count() >= 5;
        // Limit one-frame decisions to signals below -42 dBFS (the VAD threshold).
        let edge = !matched
            && power < 0.000126
            && distributed
            && fraction > 0.88
            && (onset || near_floor)
            && !single_tone(frame);
        self.edge_ticks = if edge {
            self.edge_ticks.saturating_sub(1)
        } else {
            0
        };
        if !matched && self.hold == 0 && !edge && self.reduced == 0. {
            return;
        }
        let mut next = self.model;
        let mut cancel = 1.;
        let mut reduced = 0.;
        if matched {
            self.hold = 35;
            self.quiet_power = power;
            self.edge_ticks = 3;
            let update = if self.reduced == 0. { 1. } else { 0.65 };
            for (v, measured) in next.iter_mut().zip(now) {
                *v += update * (measured - *v);
            }
            // Only duck the small broadband residue when essentially the
            // entire block is explained by the detected line spectrum.
            reduced = 0.92 * ((fraction - 0.91) / 0.07).clamp(0., 1.);
        } else if edge {
            next = ZERO;
            self.hold = 0;
            if onset {
                self.quiet_power = power;
                self.edge_ticks = 1;
            }
            reduced = 0.9;
        } else if self.hold > 0 {
            // Freeze the learned amplitudes under speech, then expire them.
            // A cut or a phase discontinuity must not synthesize a new tone.
            self.hold -= 1;
            let predicted = dot(&next, &next).max(1e-12);
            let projection = dot(&now, &next);
            if power < 0.25 * predicted || (projection < -0.4 * predicted && power < 3. * predicted)
            {
                self.release();
                return;
            }
            // An unrelated quiet note can project onto just one harmonic.
            // Only use the frozen model when it is masked by louder speech.
            cancel = (projection / predicted).clamp(0., 1.)
                * (power / predicted - 1.).clamp(0., 1.)
                * (self.hold as f32 / 5.).min(1.);
        }

        if start {
            self.reduced = reduced;
        }
        // Crossfade successive estimates over 2 ms within this tick.
        const FADE: usize = TICK / 5;
        for (i, (sample, row)) in frame.iter_mut().zip(basis).enumerate() {
            let t = ((i + 1) as f32 / FADE as f32).min(1.);
            let estimate = cancel * dot(row, &next);
            let prior = if i < FADE {
                self.last_cancel * dot(row, &self.model)
            } else {
                estimate
            };
            let gain = 1. - (self.reduced + t * (reduced - self.reduced));
            *sample = ((*sample - (prior + t * (estimate - prior))) * gain).clamp(-1., 1.);
        }
        self.reduced = reduced;
        self.last_cancel = cancel;
        self.model = if self.hold == 0 {
            ZERO
        } else {
            next.map(|v| -v)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(tick: usize, hz: f32) -> [f32; TICK] {
        std::array::from_fn(|i| {
            let t = (tick * TICK + i) as f32 / RATE as f32;
            0.003 * (std::f32::consts::TAU * hz * t).sin()
        })
    }

    fn buzz(tick: usize) -> [f32; TICK] {
        // A drifting mains source with its fundamental already filtered out.
        let mut frame = [0.; TICK];
        for multiple in [3., 5., 7., 9., 11., 13.] {
            for (out, partial) in frame.iter_mut().zip(tone(tick, 50.08 * multiple)) {
                *out += partial * 0.5;
            }
        }
        frame
    }

    fn energy(frame: &[f32; TICK]) -> f32 {
        frame.iter().map(|v| v * v).sum()
    }

    #[test]
    fn tracks_harmonics_without_the_fundamental_or_a_lookahead() {
        let mut hum = Hum::new();
        for tick in 0..32 {
            let mut frame = buzz(tick);
            let before = energy(&frame);
            hum.process(&mut frame);
            if tick >= 2 {
                assert!(energy(&frame) < before * 0.01);
            }
        }
        let mut silence = [0.; TICK];
        hum.process(&mut silence);
        assert_eq!(silence, [0.; TICK]);
        assert_eq!(hum.hold, 0);
    }

    #[test]
    fn leaves_isolated_notes_intact_and_releases_for_a_quiet_voice() {
        let mut hum = Hum::new();
        for hz in [97., 150., 250., 300., 350., 400., 450., 650., 700., 850.] {
            hum.reset();
            let mut note = tone(0, hz);
            hum.process(&mut note);
            assert_eq!(note, tone(0, hz));
            for tick in 1..8 {
                hum.process(&mut buzz(tick));
            }
            for tick in 8..20 {
                let mut note = tone(tick, hz);
                hum.process(&mut note);
                assert!(energy(&note) > 0.70 * energy(&tone(tick, hz)));
            }
        }
    }

    #[test]
    fn does_not_learn_a_new_speaker_as_noise() {
        let mut hum = Hum::new();
        for tick in 0..12 {
            hum.process(&mut buzz(tick));
        }
        for tick in 12..60 {
            let voice = tone(tick, 183.).map(|sample| sample * 20.);
            let mut mix = buzz(tick);
            for (s, v) in mix.iter_mut().zip(voice) {
                *s += v;
            }
            hum.process(&mut mix);
            assert!((0.8..1.2).contains(&(energy(&mix) / energy(&voice))));
        }
        assert_eq!(hum.hold, 0);
        hum.reset();
        let mut voice = tone(0, 172.);
        hum.process(&mut voice);
        assert_eq!(voice, tone(0, 172.));
    }
}
