//! Bounded microphone and echo-reference conversion used by all native hosts.
use super::mixer::{RATE, TICK};
use crate::{Error, Result};
use rtrb::{Consumer, Producer, RingBuffer};
use rubato::{
    Resampler, SincFixedOut, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::time::Instant;

// Only non-native device rates pay for this. A short windowed sinc keeps
// energy above the lower Nyquist limit out of the audible band. Bound
// filter delay at two milliseconds even for Bluetooth telephony rates.
pub(super) fn filter(input: u32, output: u32) -> SincInterpolationParameters {
    SincInterpolationParameters {
        sinc_len: (64 * input.div_ceil(output)).min(input / 250) as usize,
        f_cutoff: 0.9,
        oversampling_factor: 64,
        interpolation: SincInterpolationType::Linear,
        window: WindowFunction::Blackman,
    }
}

// A callback already in progress when PTT is released may finish writing
// after the worker has drained the ring. Keep its epoch on the sample.
#[derive(Clone, Copy)]
pub(super) struct Sample {
    pub(super) epoch: u64,
    pub(super) value: f32,
    // Reuse the alignment padding. Time is sampled once per callback or
    // worker block, never per sample. Queues span at most a few milliseconds.
    pub(super) at_ms: u32,
}

pub(super) const MAX_AGE_MS: u32 = crate::voice::MAX_QUEUE_AGE.as_millis() as u32;
pub(super) fn fresh(now: u32, at: u32, limit: u32) -> bool {
    // The producer can publish a newer block while the consumer is reading.
    // Signed subtraction also handles the low millisecond word wrapping.
    (now.wrapping_sub(at) as i32) <= limit as i32
}

pub(super) struct Reader {
    pub(super) start: Instant,
    oldest: Option<u32>,
    ring: Consumer<Sample>,
    raw: Vec<f32>,
    period: usize,
    fill: usize,
    convert: Option<SincFixedOut<f32>>,
    epoch: u64,
}
impl Reader {
    pub(super) fn new(rate: u32) -> Result<(Producer<Sample>, Self)> {
        let period = rate as usize / 100;
        let convert = if rate == RATE {
            None
        } else {
            Some(
                SincFixedOut::new(RATE as f64 / rate as f64, 1., filter(rate, RATE), TICK, 1)
                    .map_err(|_| Error::AudioDevice)?,
            )
        };
        let max = convert.as_ref().map_or(TICK, Resampler::input_frames_max);
        let (tx, ring) = RingBuffer::new(period * 12);
        let mut reader = Self {
            start: Instant::now(),
            oldest: None,
            ring,
            raw: vec![0.; max],
            period,
            fill: 0,
            convert,
            epoch: 0,
        };
        reader.clear();
        Ok((tx, reader))
    }
    pub(super) fn clear(&mut self) {
        self.oldest = None;
        self.fill = 0;
        if let Some(convert) = self.convert.as_mut() {
            convert.reset();
            // Prime the short filter with silence instead of waiting for
            // another 10 ms of live speech after opening or a gate change.
            self.fill = convert.input_frames_next().saturating_sub(self.period);
            self.raw[..self.fill].fill(0.);
        }
    }
    pub(super) fn read(&mut self, epoch: u64) -> Result<Option<[f32; TICK]>> {
        self.read_at(epoch, self.start.elapsed().as_millis() as u32)
    }
    pub(super) fn read_at(&mut self, epoch: u64, now: u32) -> Result<Option<[f32; TICK]>> {
        if self.epoch != epoch || self.oldest.is_some_and(|at| !fresh(now, at, MAX_AGE_MS)) {
            self.clear();
            self.epoch = epoch;
        }
        let n = self.ring.slots();
        // AVAudioSinkNode can deliver 85 ms of fresh samples at once. In
        // that host rely on the per-callback age check below, not the size
        // of a burst, to decide whether to discard delayed input.
        if cfg!(feature = "audio") && n > self.period * 5 {
            // Drop latency after a stalled device callback. Keep the newest
            // two ticks and never carry old resampler state through the gap.
            if let Ok(block) = self.ring.read_chunk(n - self.period * 2) {
                block.commit_all();
            }
            self.clear();
        }
        let needed = self
            .convert
            .as_ref()
            .map_or(TICK, Resampler::input_frames_next);
        while self.fill < needed {
            let Ok(sample) = self.ring.pop() else {
                return Ok(None);
            };
            if sample.epoch == epoch && fresh(now, sample.at_ms, MAX_AGE_MS) {
                self.oldest.get_or_insert(sample.at_ms);
                self.raw[self.fill] = sample.value;
                self.fill += 1;
            }
        }
        self.fill = 0;
        self.oldest = None;
        let mut out = [0.; TICK];
        if let Some(convert) = &mut self.convert {
            convert
                .process_into_buffer(&[&self.raw[..needed]], &mut [&mut out], None)
                .map_err(|_| Error::AudioDevice)?;
        } else {
            out.copy_from_slice(&self.raw);
        }
        Ok(Some(out))
    }
}
