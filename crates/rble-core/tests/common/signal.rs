use rble_core::audio::mixer::{FRAME, RATE, TICK};
pub fn voice_frame(n: usize, phase: &mut f32) -> [f32; FRAME] {
    std::array::from_fn(|i| {
        let t = (n * FRAME + i) as f32 / RATE as f32;
        let f0 = 144. + 32. * (t * 5.).sin();
        *phase = (*phase + std::f32::consts::TAU * f0 / RATE as f32) % std::f32::consts::TAU;
        (0.13 * phase.sin()
            + 0.22 * (4. * *phase).sin()
            + 0.08 * (11. * *phase).sin()
            + 0.03 * (34. * *phase).sin())
            * (0.6 + 0.3 * (t * 12.).cos())
    })
}

// Estimate the signal shift separately from CPU execution time. A sweep
// across the full synthetic signal avoids locking to one pitch period.
// Decimate the evaluation points, not the delay search; resolution is one sample.
pub fn delay_samples(input: &[f32], output: &[f32]) -> usize {
    let max = 4 * TICK;
    let score = |lag: usize| {
        let (mut cross, mut energy) = (0.0f64, 0.0f64);
        for i in (0..input.len() - max).step_by(19) {
            let y = f64::from(output[i + lag]);
            cross += f64::from(input[i]) * y;
            energy += y * y;
        }
        cross / energy.max(1e-16).sqrt()
    };
    (0..=max)
        .map(|lag| (lag, score(lag)))
        .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
        .unwrap()
        .0
}
