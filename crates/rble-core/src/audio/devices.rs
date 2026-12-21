//! Device callbacks only convert interleaved samples and access lock-free rings.
//! Resampling, Opus, network and UI notifications happen off the audio thread.
use super::samples::{MAX_AGE_MS, Reader, Sample, filter, fresh};
use super::{
    Gate, Meter,
    mixer::{FRAME, RATE, TICK},
};
use crate::{Error, Result};
use cpal::{
    Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig, SupportedStreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use rtrb::{Consumer, Producer, RingBuffer};
use rubato::{Resampler, SincFixedIn};
use serde::Serialize;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

#[cfg(target_os = "ios")]
pub(super) mod ios;

#[derive(Clone, Default, Serialize)]
pub struct Devices {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
}
// Only read direction and name. Device enumeration must never open streams,
// start I/O, request microphone access, or expose hardware identifiers.
pub fn devices() -> Devices {
    let mut list = Devices::default();
    for device in cpal::default_host().devices().into_iter().flatten() {
        let Ok(info) = device.description() else {
            continue;
        };
        let name = info.name();
        if name.is_empty() {
            continue;
        }
        if info.supports_input() {
            list.inputs.push(name.to_owned());
        }
        if info.supports_output() {
            list.outputs.push(name.to_owned());
        }
    }
    for names in [&mut list.inputs, &mut list.outputs] {
        names.sort_unstable();
        names.dedup();
    }
    list
}
fn select(name: &str, input: bool) -> Result<(Device, SupportedStreamConfig)> {
    let host = cpal::default_host();
    let with_config = |device: Device| {
        let config = if input {
            device.default_input_config()
        } else {
            device.default_output_config()
        };
        config.ok().map(|config| (device, config))
    };
    let (device, config) = if name.is_empty() {
        let default = if input {
            host.default_input_device()
        } else {
            host.default_output_device()
        };
        default.and_then(with_config)
    } else {
        host.devices()
            .map_err(|_| Error::AudioDevice)?
            .filter(|d| {
                d.description().is_ok_and(|info| {
                    info.name() == name
                        && if input {
                            info.supports_input()
                        } else {
                            info.supports_output()
                        }
                })
            })
            .find_map(with_config)
    }
    .ok_or(Error::AudioDevice)?;
    if !(1..=32).contains(&config.channels()) || !(8000..=192000).contains(&config.sample_rate()) {
        return Err(Error::AudioDevice);
    }
    Ok((device, config))
}

struct Convert {
    resampler: Option<SincFixedIn<f32>>,
    output: Vec<f32>,
    period: usize,
    initial: bool,
}
impl Convert {
    fn new(rate: u32) -> Result<Self> {
        let resampler = if rate == RATE {
            None
        } else {
            Some(
                SincFixedIn::new(rate as f64 / RATE as f64, 1., filter(RATE, rate), TICK, 1)
                    .map_err(|_| Error::AudioDevice)?,
            )
        };
        let size = resampler.as_ref().map_or(0, Resampler::output_frames_max);
        Ok(Self {
            resampler,
            output: vec![0.; size],
            period: rate.div_ceil(100) as usize,
            initial: true,
        })
    }
    fn convert<'a>(&'a mut self, samples: &'a [f32; TICK]) -> Result<&'a [f32]> {
        let Some(resampler) = &mut self.resampler else {
            return Ok(samples);
        };
        let (_, mut n) = resampler
            .process_into_buffer(&[samples], std::slice::from_mut(&mut self.output), None)
            .map_err(|_| Error::AudioDevice)?;
        // Fill just the initial group delay. A short first packet would
        // otherwise enqueue another whole tick to reach the callback target.
        if std::mem::take(&mut self.initial) && n < self.period {
            let delay = self.period - n;
            self.output.copy_within(..n, delay);
            self.output[..delay].fill(0.);
            n = self.period;
        }
        Ok(&self.output[..n])
    }
    fn reset(&mut self) {
        self.initial = true;
        if let Some(resampler) = self.resampler.as_mut() {
            resampler.reset();
        }
    }
}

macro_rules! stream {
    ($format:expr,$builder:ident,$($args:expr),*) => {
        match $format {
            SampleFormat::F32=>$builder::<f32>($($args),*),
            SampleFormat::F64=>$builder::<f64>($($args),*),
            SampleFormat::I16=>$builder::<i16>($($args),*),
            SampleFormat::I24=>$builder::<cpal::I24>($($args),*),
            SampleFormat::I32=>$builder::<i32>($($args),*),
            SampleFormat::U16=>$builder::<u16>($($args),*),
            _=>Err(Error::AudioDevice)
        }
    };
}
// Only the stream owner calls CPAL. Callbacks always notify the DSP worker,
// even when opening or closing the other endpoint is blocked in the OS.
#[derive(Clone)]
struct Notify {
    failed: Arc<AtomicBool>,
    meter: Arc<Meter>,
    worker: std::thread::Thread,
}
impl Notify {
    fn new(worker: std::thread::Thread, meter: Arc<Meter>) -> Self {
        Self {
            meter,
            failed: Arc::new(AtomicBool::new(false)),
            worker,
        }
    }
    fn error(&self) -> impl FnMut(cpal::Error) + Send + 'static {
        let notify = self.clone();
        move |err| {
            // These notifications do not invalidate the stream. Tearing it
            // down on a short underrun would turn a glitch into a long gap.
            match err.kind() {
                cpal::ErrorKind::Xrun => {
                    notify.meter.driver_xruns.fetch_add(1, Ordering::Relaxed);
                    return;
                }
                cpal::ErrorKind::DeviceChanged | cpal::ErrorKind::RealtimeDenied => return,
                _ => {}
            }
            notify.failed.store(true, Ordering::Release);
            notify.worker.unpark();
        }
    }
}

pub(super) struct Input {
    failed: Arc<AtomicBool>,
    reader: Reader,
}

struct Recorder {
    channels: usize,
    ring: Producer<Sample>,
    start: Instant,
    gate: Arc<Gate>,
    notify: Notify,
}
// Approximately one 16-bit PCM step. This is a diagnostics counter, never
// a speech gate: keep sending quiet samples through the normal DSP.
const SIGNAL: f32 = 1. / 32768.;
impl Recorder {
    fn accept<T: SizedSample>(&mut self, data: &[T], delay_us: u64)
    where
        f32: FromSample<T>,
    {
        let meter = &self.notify.meter;
        meter.input_callbacks.fetch_add(1, Ordering::Relaxed);
        let epoch = self.gate.revision();
        if epoch & super::RECORD == 0 {
            return;
        }
        let at_ms = self.start.elapsed().as_millis() as u32;
        meter.input_us.store(delay_us, Ordering::Relaxed);
        let mut signal = false;
        for frame in data.chunks_exact(self.channels) {
            let value =
                frame.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() / self.channels as f32;
            signal |= value.abs() >= SIGNAL;
            if self
                .ring
                .push(Sample {
                    epoch,
                    value,
                    at_ms,
                })
                .is_err()
            {
                meter.capture_overflows.fetch_add(1, Ordering::Relaxed);
                break;
            }
        }
        if signal {
            meter.input_signal.fetch_add(1, Ordering::Relaxed);
        }
        self.notify.worker.unpark();
    }
}

fn capture<T: SizedSample>(
    device: &Device,
    config: StreamConfig,
    mut recorder: Recorder,
) -> Result<Stream>
where
    f32: FromSample<T>,
{
    let error = recorder.notify.error();
    device
        .build_input_stream(
            config,
            move |data: &[T], info| {
                let ts = info.timestamp();
                recorder.accept(
                    data,
                    ts.callback.duration_since(ts.capture).as_micros() as u64,
                );
            },
            error,
            None,
        )
        .map_err(|_| Error::AudioDevice)
}
impl Input {
    pub fn open(
        name: &str,
        gate: Arc<Gate>,
        worker: std::thread::Thread,
        meter: Arc<Meter>,
    ) -> Result<(CaptureStream, Self)> {
        #[cfg(target_os = "android")]
        if name.is_empty() {
            let (recorder, input) =
                Self::prepare(1, RATE, gate.clone(), worker.clone(), meter.clone())?;
            if let Ok(stream) = android::capture(recorder) {
                return Ok((CaptureStream::Voice { _stream: stream }, input));
            }
            // Some vendor routes reject a low-latency mono stream. Reuse
            // the existing default-device path only if opening it failed.
        }
        let (dev, spec) = select(name, true)?;
        let config = spec.config();
        let (recorder, input) = Self::prepare(
            config.channels as usize,
            config.sample_rate,
            gate,
            worker,
            meter,
        )?;
        let stream = stream!(spec.sample_format(), capture, &dev, config, recorder)?;
        stream.play().map_err(|_| Error::AudioDevice)?;
        #[cfg(target_os = "android")]
        let stream = CaptureStream::Default { _stream: stream };
        Ok((stream, input))
    }
    fn prepare(
        channels: usize,
        rate: u32,
        gate: Arc<Gate>,
        worker: std::thread::Thread,
        meter: Arc<Meter>,
    ) -> Result<(Recorder, Self)> {
        let (ring, reader) = Reader::new(rate)?;
        meter.input_us.store(0, Ordering::Relaxed);
        let notify = Notify::new(worker, meter);
        Ok((
            Recorder {
                channels,
                ring,
                start: reader.start,
                gate,
                notify: notify.clone(),
            },
            Self {
                failed: notify.failed,
                reader,
            },
        ))
    }
    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }
    pub fn reset_filter(&mut self) {
        self.reader.clear();
    }
    pub fn frame(&mut self, epoch: u64) -> Result<Option<[f32; FRAME]>> {
        self.reader.read(epoch)
    }
}

// A device that asks for e.g. 512 samples sometimes needs two 480-sample
// mixes in a row. Publish an absolute, non-renewable deadline to the worker
// only after observing a regular callback clock. No timer runs on the driver.
struct Schedule {
    active: AtomicBool,
    start: Instant,
    target: AtomicUsize,
    until_us: AtomicU64,
    // Diagnostics for the optional silent hardware test only. Popping a
    // sample is not proof that it passed the age and gate checks.
    #[cfg(test)]
    rendered: AtomicUsize,
    #[cfg(test)]
    discarded: AtomicUsize,
    #[cfg(test)]
    short: AtomicUsize,
}
impl Schedule {
    fn new(rate: usize) -> Self {
        Self {
            active: AtomicBool::new(false),
            start: Instant::now(),
            target: AtomicUsize::new(rate / 50),
            until_us: AtomicU64::new(0),
            #[cfg(test)]
            rendered: AtomicUsize::default(),
            #[cfg(test)]
            discarded: AtomicUsize::default(),
            #[cfg(test)]
            short: AtomicUsize::default(),
        }
    }
    fn deadline(&self) -> Option<Instant> {
        let until = self.until_us.load(Ordering::Acquire);
        if until == 0 {
            return None;
        }
        let deadline = self.start + Duration::from_micros(until);
        (Instant::now() < deadline).then_some(deadline)
    }
}
#[derive(Default)]
struct Cadence {
    previous: Option<Instant>,
    size: usize,
    regular: u8,
    #[cfg(target_os = "android")]
    reserve: MobileReserve,
}

// Android can split a native burst into several callbacks sent back-to-back.
// Add one tick only after actual starvation, then step back after two seconds
// of clean playback. A silent channel never requests extra audio.
#[cfg(any(target_os = "android", test))]
#[derive(Default)]
struct MobileReserve {
    remaining: usize,
}
#[cfg(any(target_os = "android", test))]
impl MobileReserve {
    fn target(&mut self, frames: usize, starved: bool) -> usize {
        self.remaining = if starved {
            2 * RATE as usize
        } else {
            self.remaining.saturating_sub(frames)
        };
        let base = super::playback_target(RATE as usize, frames);
        if self.remaining > 0 {
            (base + TICK).min(RATE as usize / 20)
        } else {
            base
        }
    }
}
// Sampled by the AAudio callback at most four times per second. Once
// underruns stop, release only the extra bursts we asked for, never a
// larger minimum negotiated by the driver. Avoid oscillating after a dip.
#[cfg(any(target_os = "android", test))]
#[derive(Default)]
struct BurstReserve {
    stable_checks: u16,
    floor: i32,
    cooldown: u16,
}
#[cfg(any(target_os = "android", test))]
impl BurstReserve {
    fn adjust(&mut self, frames: i32, burst: i32, lost: bool) -> Option<i32> {
        if frames <= 0 || burst <= 0 {
            return None;
        }
        if lost {
            if self.cooldown > 0 {
                self.cooldown = 4 * 180;
            }
            self.stable_checks = 0;
            let cap = burst.saturating_mul(4).min(RATE as i32 * 30 / 1000);
            let target = frames.saturating_add(burst).min(cap);
            if target > frames {
                if self.floor == 0 {
                    self.floor = frames.max(burst.saturating_mul(2));
                }
                return Some(target);
            }
        } else if self.cooldown > 0 {
            self.cooldown -= 1;
        } else if self.floor > 0 {
            self.stable_checks += 1;
            if self.stable_checks >= 4 * 45 {
                self.stable_checks = 0;
                self.cooldown = 4 * 15;
                let target = (frames - burst).max(self.floor);
                if target <= self.floor {
                    self.floor = 0;
                }
                return (target < frames).then_some(target);
            }
        }
        None
    }
}

impl Cadence {
    fn callback(&mut self, at: Instant, schedule: &Schedule, rate: usize, size: usize) {
        let elapsed = self
            .previous
            .replace(at)
            .map(|last| at.saturating_duration_since(last));
        let period = Duration::from_micros((size * 1_000_000 / rate) as u64);
        self.regular = if size == self.size
            && elapsed.is_some_and(|d| d.abs_diff(period) <= Duration::from_millis(1))
        {
            self.regular.saturating_add(1)
        } else {
            0
        };
        self.size = size;
        let budget = super::reorder_budget(rate, size);
        let until = if self.regular >= 8 && !budget.is_zero() {
            (at - schedule.start + budget).as_micros() as u64
        } else {
            0
        };
        #[cfg(not(target_os = "android"))]
        schedule
            .target
            .store(super::playback_target(rate, size), Ordering::Relaxed);
        schedule.until_us.store(until, Ordering::Release);
    }
}

pub(super) struct Output {
    failed: Arc<AtomicBool>,
    samples: Producer<Sample>,
    reference: Reader,
    convert: Convert,
    capacity: usize,
    schedule: Arc<Schedule>,
    grace_enabled: bool,
    meter: Arc<Meter>,
    initial_xruns: u64,
}
struct Renderer {
    channels: usize,
    rate: usize,
    ring: Consumer<Sample>,
    reference: Producer<Sample>,
    schedule: Arc<Schedule>,
    gate: Arc<Gate>,
    notify: Notify,
    cadence: Cadence,
}

impl Renderer {
    fn fill<T: SizedSample + FromSample<f32>>(&mut self, data: &mut [T], delay_us: u64) {
        let (channels, rate) = (self.channels, self.rate);
        let (ring, reference) = (&mut self.ring, &mut self.reference);
        let (schedule, gate, meter) = (&self.schedule, &self.gate, &self.notify.meter);
        meter.output_callbacks.fetch_add(1, Ordering::Relaxed);
        let now = Instant::now();
        let size = data.len() / channels;
        self.cadence.callback(now, schedule, rate, size);
        let at_ms = now.saturating_duration_since(schedule.start).as_millis() as u32;
        // Respect slow Bluetooth periods. A stopped driver must not
        // play a stale queue after it resumes.
        let limit = MAX_AGE_MS.max((size * 1000 / rate) as u32 + 10);
        meter.output_us.store(delay_us, Ordering::Relaxed);
        let epoch = gate.revision();
        let enabled = epoch & super::DEAF == 0;
        let consumed = !ring.is_empty();
        let active = enabled && schedule.active.load(Ordering::Acquire);
        let mut short = false;
        let mut signal = false;
        #[cfg(test)]
        let (mut read, mut rendered) = (0, 0);
        for frame in data.chunks_exact_mut(channels) {
            let sample = ring.pop().ok();
            short |= sample.is_none();
            #[cfg(test)]
            {
                read += usize::from(sample.is_some());
            }
            let valid = sample.filter(|item| {
                enabled && item.epoch == super::room(epoch) && fresh(at_ms, item.at_ms, limit)
            });
            #[cfg(test)]
            {
                rendered += usize::from(valid.is_some());
            }
            let value = valid.map_or(0., |item| item.value);
            signal |= value.abs() >= SIGNAL;
            frame.fill(T::from_sample(value));
            if epoch & super::REFERENCE != 0 {
                let _ = reference.push(Sample {
                    epoch,
                    value,
                    at_ms,
                });
            }
        }
        #[cfg(test)]
        {
            if read < size && schedule.rendered.load(Ordering::Relaxed) > 0 {
                schedule.short.fetch_add(size - read, Ordering::Relaxed);
            }
            schedule
                .discarded
                .fetch_add(read - rendered, Ordering::Relaxed);
            schedule.rendered.fetch_add(rendered, Ordering::Release);
        }
        if signal {
            meter.output_signal.fetch_add(1, Ordering::Relaxed);
        }
        if active && short {
            meter.playback_shortages.fetch_add(1, Ordering::Relaxed);
        }
        #[cfg(target_os = "android")]
        schedule.target.store(
            self.cadence.reserve.target(size, active && short),
            Ordering::Relaxed,
        );
        if consumed || active {
            self.notify.worker.unpark();
        }
    }
}

#[cfg(not(target_os = "android"))]
type PlaybackStream = Stream;
#[cfg(not(target_os = "android"))]
type CaptureStream = Stream;

#[cfg(target_os = "android")]
pub(super) enum CaptureStream {
    Voice { _stream: android::CaptureStream },
    Default { _stream: Stream },
}

#[cfg(not(target_os = "android"))]
fn playback<T: SizedSample + FromSample<f32>>(
    device: &Device,
    config: StreamConfig,
    mut renderer: Renderer,
) -> Result<Stream> {
    let error = renderer.notify.error();
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [T], info| {
                let ts = info.timestamp();
                renderer.fill(
                    data,
                    ts.playback.duration_since(ts.callback).as_micros() as u64,
                );
            },
            error,
            None,
        )
        .map_err(|_| Error::AudioDevice)?;
    stream.play().map_err(|_| Error::AudioDevice)?;
    Ok(stream)
}

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
use android::PlaybackStream;

impl Output {
    pub fn open(
        name: &str,
        gate: Arc<Gate>,
        worker: std::thread::Thread,
        meter: Arc<Meter>,
    ) -> Result<(PlaybackStream, Self)> {
        #[cfg(not(target_os = "android"))]
        let (dev, spec) = select(name, false)?;
        #[cfg(not(target_os = "android"))]
        let (channels, rate) = (spec.channels() as usize, spec.sample_rate());
        #[cfg(target_os = "android")]
        let (channels, rate) = {
            // Android routes by communication device in VoiceService.
            if !name.is_empty() {
                return Err(Error::AudioDevice);
            }
            (1, RATE)
        };
        let (renderer, output) = Self::prepare(channels, rate, gate, worker, meter)?;
        #[cfg(not(target_os = "android"))]
        let stream = stream!(
            spec.sample_format(),
            playback,
            &dev,
            spec.config(),
            renderer
        )?;
        #[cfg(target_os = "android")]
        let stream = android::playback(renderer)?;
        Ok((stream, output))
    }
    fn prepare(
        channels: usize,
        rate: u32,
        gate: Arc<Gate>,
        worker: std::thread::Thread,
        meter: Arc<Meter>,
    ) -> Result<(Renderer, Self)> {
        let capacity = rate as usize / 10;
        let (samples, rx) = RingBuffer::new(capacity);
        let (tap, mut reference) = Reader::new(rate)?;
        meter.output_us.store(0, Ordering::Relaxed);
        let notify = Notify::new(worker, meter.clone());
        let schedule = Arc::new(Schedule::new(rate as usize));
        reference.start = schedule.start;
        let renderer = Renderer {
            channels,
            rate: rate as usize,
            ring: rx,
            reference: tap,
            schedule: schedule.clone(),
            gate,
            notify: notify.clone(),
            cadence: Cadence::default(),
        };
        Ok((
            renderer,
            Self {
                failed: notify.failed,
                samples,
                reference,
                capacity,
                schedule,
                grace_enabled: true,
                initial_xruns: meter.driver_xruns.load(Ordering::Relaxed),
                meter,
                convert: Convert::new(rate)?,
            },
        ))
    }
    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }
    pub fn queued_samples(&self) -> usize {
        self.capacity - self.samples.slots()
    }
    pub fn set_active(&self, value: bool) {
        self.schedule.active.store(value, Ordering::Release);
    }
    pub fn needs_audio(&self) -> bool {
        self.queued_samples() < self.schedule.target.load(Ordering::Relaxed)
    }
    pub fn deadline(&self) -> Option<Instant> {
        if self.grace_enabled
            && self.initial_xruns == self.meter.driver_xruns.load(Ordering::Relaxed)
        {
            self.schedule.deadline()
        } else {
            None
        }
    }
    pub fn check_wakeup(&mut self, deadline: Instant) {
        // A coarse timer or a descheduled worker should revert to immediate
        // concealment for the lifetime of this device.
        if deadline.elapsed() > Duration::from_micros(3500) {
            self.grace_enabled = false;
        }
    }
    pub fn reference(&mut self, epoch: u64) -> [f32; TICK] {
        self.reference
            .read(epoch)
            .ok()
            .flatten()
            .unwrap_or([0.; TICK])
    }
    pub fn reset_filters(&mut self) {
        self.convert.reset();
        self.reference.clear();
    }
    pub fn send(&mut self, epoch: u64, tick: &[f32; TICK]) -> Result<()> {
        let block = self.convert.convert(tick)?;
        let at_ms = self.schedule.start.elapsed().as_millis() as u32;
        self.samples
            .write_chunk_uninit(block.len())
            .map_err(|_| Error::AudioDevice)?
            .fill_from_iter(block.iter().map(|&value| Sample {
                epoch: super::room(epoch),
                value,
                at_ms,
            }));
        Ok(())
    }
}

#[cfg(test)]
#[path = "driver_test.rs"]
mod driver_test;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mobile_reserve_is_bounded_and_recovers_at_the_sample_clock() {
        for period in [96, 192, 240, 480, 960, 1_920, 2_400] {
            let mut reserve = MobileReserve::default();
            let base = reserve.target(period, false);
            assert_eq!(base, super::super::playback_target(RATE as usize, period));
            assert_eq!(reserve.target(period, true), (base + TICK).min(2_400));
            for _ in 0..(96_000 / period - 1) {
                assert_eq!(reserve.target(period, false), (base + TICK).min(2_400));
            }
            assert_eq!(reserve.target(period, false), base);
        }
    }
    #[test]
    fn mobile_reserve_tunes_in_bursts_and_does_not_shrink_an_unmodified_stream() {
        let mut reserve = BurstReserve::default();
        for _ in 0..600 {
            assert_eq!(reserve.adjust(768, 192, false), None);
        }
        assert_eq!(reserve.adjust(384, 192, true), Some(576));
        assert_eq!(reserve.adjust(576, 192, true), Some(768));
        assert_eq!(reserve.adjust(768, 192, true), None);
        for _ in 0..179 {
            assert_eq!(reserve.adjust(768, 192, false), None);
        }
        assert_eq!(reserve.adjust(768, 192, false), Some(576));
        assert_eq!(reserve.adjust(576, 192, true), Some(768));
        for _ in 0..600 {
            assert_eq!(reserve.adjust(768, 192, false), None);
        }
        assert_eq!(reserve.adjust(1920, 960, true), None);
        let mut clipped = BurstReserve::default();
        assert_eq!(clipped.adjust(1300, 480, true), Some(1440));
        for _ in 0..179 {
            let _ = clipped.adjust(1440, 480, false);
        }
        assert_eq!(clipped.adjust(1440, 480, false), Some(1300));
    }
    #[test]
    fn headset_and_phone_buses_pass_audio_in_both_directions_and_respect_mute() {
        use crate::audio::{Options, RECORD};
        for rate in [8_000, 16_000, 24_000, 32_000, 44_100, 48_000] {
            for (mic, speaker) in [(1, 1), (1, 2), (2, 2)] {
                let gate = Arc::new(Gate(AtomicU64::new(RECORD)));
                let meter = Arc::new(Meter::default());
                let thread = std::thread::current();
                let (mut recorder, mut input) =
                    Input::prepare(mic, rate, gate.clone(), thread.clone(), meter.clone()).unwrap();
                let (mut renderer, mut output) =
                    Output::prepare(speaker, rate, gate.clone(), thread, meter.clone()).unwrap();
                let frames = rate as usize / 100;
                let signal: Vec<_> = (0..frames * mic)
                    .map(|i| {
                        (std::f32::consts::TAU * 5. * (i / mic) as f32 / frames as f32).sin() * 0.3
                    })
                    .collect();
                let mut rendered = vec![0_f32; frames * speaker];
                for _ in 0..6 {
                    recorder.accept(&signal, 1_000);
                    let pcm = input.frame(RECORD).unwrap().unwrap();
                    assert!(pcm.iter().any(|x| x.abs() > 0.1));
                    output.send(RECORD, &pcm).unwrap();
                    renderer.fill(&mut rendered, 2_000);
                    assert!(rendered.iter().any(|x| x.abs() > 0.1));
                    assert!(
                        rendered
                            .chunks_exact(speaker)
                            .all(|c| c[0] == c[speaker - 1])
                    );
                }
                assert_eq!(meter.snapshot().input_callbacks, 6);
                assert_eq!(meter.snapshot().output_callbacks, 6);
                assert_eq!(meter.snapshot().input_signal, 6);
                assert_eq!(meter.snapshot().output_signal, 6);
                recorder.accept(&signal, 1_000);
                output.send(RECORD, &[0.7; TICK]).unwrap();
                gate.set(&Options {
                    deaf: true,
                    ..Default::default()
                });
                recorder.accept(&signal, 1_000);
                assert!(input.frame(gate.revision()).unwrap().is_none());
                renderer.fill(&mut rendered, 2_000);
                assert!(rendered.iter().all(|x| *x == 0.));
                assert_eq!(meter.snapshot().input_signal, 7);
                assert_eq!(meter.snapshot().output_signal, 6);
            }
        }
    }

    /// Exercise an actual output callback and the worker's wake-up path.
    /// Never open an input device or change the volume or nominal sample rate.
    #[test]
    #[ignore = "requires an available system output device"]
    fn silent_output_driver() {
        use std::{
            thread,
            time::{Duration, Instant},
        };
        let meter = Arc::new(Meter::default());
        let gate = Arc::new(Gate(Default::default()));
        gate.set(&super::super::Options::listen_only());
        let (_native, mut endpoint) =
            Output::open("", gate.clone(), thread::current(), meter.clone())
                .expect("default output unavailable");
        let start = Instant::now();
        let mut ticks = 0;
        let mut budget = Vec::new();
        let mut parked = Vec::new();
        while start.elapsed() < Duration::from_secs(3) {
            assert!(!endpoint.failed());
            // Exercise a missing packet every few periods with the actual
            // driver schedule. The playout ring contains only silence.
            if ticks % 7 == 0
                && endpoint.needs_audio()
                && let Some(until) = endpoint.deadline()
            {
                thread::park_timeout(until.saturating_duration_since(Instant::now()));
                endpoint.check_wakeup(until);
                parked.push(until.elapsed().as_micros());
            }
            while endpoint.needs_audio() {
                endpoint.send(gate.revision(), &[0.; TICK]).unwrap();
                ticks += 1;
            }
            if let Some(us) = meter.snapshot().output_us {
                budget.push(us);
            }
            thread::park_timeout(Duration::from_millis(120));
        }
        budget.sort_unstable();
        let median = budget.get(budget.len() / 2);
        let rate = endpoint.capacity * 10;
        eprintln!(
            "Silent output {rate} Hz, {ticks} ticks, target {} samples, driver median {median:?} us, xruns {}",
            endpoint.schedule.target.load(Ordering::Relaxed),
            meter.snapshot().driver_xruns
        );
        eprintln!(
            "Reorder deadlines {}, largest overshoot {:?} us",
            parked.len(),
            parked.iter().max()
        );
        assert!((260..=310).contains(&ticks));
        assert_eq!(meter.snapshot().input_us, None);
    }
    #[test]
    fn late_packets_receive_only_existing_stable_device_time() {
        for (rate, size) in [
            (48_000, 480),
            (44_100, 441),
            (48_000, 512),
            (16_000, 320),
            (48_000, 256),
        ] {
            let schedule = Schedule::new(rate);
            let mut clock = Cadence::default();
            let period = Duration::from_micros((size * 1_000_000 / rate) as u64);
            let mut now = schedule.start;
            for i in 0..=8 {
                clock.callback(now, &schedule, rate, size);
                if i < 8 || period < Duration::from_millis(10) {
                    assert!(schedule.deadline().is_none());
                } else {
                    assert_eq!(schedule.deadline(), Some(now + Duration::from_micros(2500)));
                }
                now += period;
            }
            clock.callback(now + Duration::from_millis(3), &schedule, rate, size);
            assert!(schedule.deadline().is_none());
            clock.callback(
                now + period + Duration::from_millis(3),
                &schedule,
                rate,
                size / 2,
            );
            assert!(schedule.deadline().is_none());
        }
    }
    #[test]
    fn only_device_failures_reopen_the_stream() {
        let meter = Arc::new(Meter::default());
        let notify = Notify::new(std::thread::current(), meter.clone());
        let mut report = notify.error();
        assert_eq!(meter.snapshot().input_us, None);
        meter.input_us.store(4500, Ordering::Relaxed);
        for kind in [
            cpal::ErrorKind::RealtimeDenied,
            cpal::ErrorKind::DeviceChanged,
            cpal::ErrorKind::Xrun,
        ] {
            report(kind.into());
        }
        assert_eq!(meter.snapshot().input_us, Some(4500));
        assert_eq!(meter.snapshot().output_us, None);
        assert_eq!(meter.snapshot().driver_xruns, 1);
        assert!(!notify.failed.load(Ordering::Acquire));
        report(cpal::ErrorKind::StreamInvalidated.into());
        assert!(notify.failed.load(Ordering::Acquire));
    }
    #[test]
    fn old_callback_after_ptt_release_cannot_enter_the_next_frame() {
        let (mut producer, mut input) = Reader::new(RATE).unwrap();
        let mut write = |epoch, value, count| {
            for _ in 0..count {
                assert!(
                    producer
                        .push(Sample {
                            epoch,
                            value,
                            at_ms: 0
                        })
                        .is_ok()
                );
            }
        };
        write(1, 0.9, TICK / 2);
        assert!(input.read(1).unwrap().is_none());
        write(1, 0.9, TICK / 2);
        write(3, 0.1, FRAME);
        assert_eq!(input.read(3).unwrap().unwrap(), [0.1; FRAME]);
        assert!(input.read(3).unwrap().is_none());
    }
    #[test]
    fn capture_stall_expires_partial_and_queued_samples() {
        assert_eq!(std::mem::size_of::<Sample>(), 16);
        let (mut tx, mut input) = Reader::new(RATE).unwrap();
        let mut send = |at_ms, value, count| {
            for _ in 0..count {
                assert!(
                    tx.push(Sample {
                        epoch: 1,
                        value,
                        at_ms
                    })
                    .is_ok()
                );
            }
        };
        send(4, 0.8, TICK / 2);
        assert!(input.read_at(1, 5).unwrap().is_none());
        send(10, 0.6, TICK);
        send(110, 0.1, TICK);
        assert_eq!(input.read_at(1, 111).unwrap().unwrap(), [0.1; TICK]);
        // A full ring retains its *oldest* samples while the worker stalls.
        send(120, 0.5, TICK * 12);
        assert!(input.read_at(1, 500).unwrap().is_none());
        send(501, 0.2, TICK);
        assert_eq!(input.read_at(1, 503).unwrap().unwrap(), [0.2; TICK]);
        assert!(fresh(10, u32::MAX - 15, MAX_AGE_MS));
        assert!(!fresh(10, u32::MAX - 55, MAX_AGE_MS));
        assert!(fresh(10, 11, MAX_AGE_MS));
    }
    #[test]
    fn first_device_period_yields_audio_at_every_rate() {
        let mut missed = Vec::new();
        for rate in [8000, 16000, 22050, 32000, 44100, 48000, 96000, 192000] {
            let (mut tx, mut rx) = Reader::new(rate).unwrap();
            let len = rate as usize / 100;
            for i in 0..len {
                assert!(
                    tx.push(Sample {
                        epoch: 1,
                        at_ms: 0,
                        value: if i == 1 { 1. } else { 0. }
                    })
                    .is_ok()
                );
            }
            if let Some(frame) = rx.read(1).unwrap() {
                let index = frame
                    .iter()
                    .enumerate()
                    .max_by(|(_, a), (_, b)| a.abs().total_cmp(&b.abs()))
                    .unwrap()
                    .0;
                eprintln!(
                    "{rate} Hz first tick, impulse at {:.3} ms",
                    index as f32 / 48.
                );
                assert!(index < 150);
                assert!(frame[index].abs() > 0.04);
            } else {
                missed.push(rate);
            }
        }
        assert!(missed.is_empty(), "buffered extra tick on {missed:?}");
    }
    #[test]
    fn downsampling_filters_out_of_band_energy() {
        let mut worst = f32::NEG_INFINITY;
        for (rate, frequency) in [
            (8000, 6700),
            (16000, 11000),
            (22050, 15300),
            (32000, 19500),
            (44100, 23400),
        ] {
            let level = |hz: usize| {
                let mut output = Convert::new(rate).unwrap();
                let mut power = 0.;
                let mut count = 0;
                for n in 0..35 {
                    let input: [f32; TICK] = std::array::from_fn(|i| {
                        (std::f64::consts::TAU * (n * TICK + i) as f64 * hz as f64 / RATE as f64)
                            .sin() as f32
                            * 0.5
                    });
                    let block = output.convert(&input).unwrap();
                    if n > 1 {
                        power += block.iter().map(|s| s * s).sum::<f32>();
                        count += block.len();
                    }
                }
                power / count as f32
            };
            let voice = level(1100);
            let alias = 10. * (level(frequency) / voice).log10();
            eprintln!("{rate} Hz / {frequency} Hz out of band {alias:.1} dB");
            assert!((0.10..0.14).contains(&voice));
            worst = worst.max(alias);
        }
        assert!(worst < -40., "audible aliasing: {worst} dB");
    }
    #[test]
    fn native_clock_conversion_is_bounded() {
        for rate in [8_000, 16_000, 22_050, 44_100, 48_000, 96_000, 192_000] {
            let (mut tx, mut input) = Reader::new(rate).unwrap();
            let mut output = Convert::new(rate).unwrap();
            let mut b = 0;
            for i in 0..100 {
                let end = (i + 1) * rate / 100;
                for _ in i * rate / 100..end {
                    assert!(
                        tx.push(Sample {
                            epoch: 1,
                            at_ms: i * 10,
                            value: 0.01
                        })
                        .is_ok()
                    );
                }
                let block = input
                    .read_at(1, i * 10)
                    .unwrap()
                    .unwrap_or_else(|| panic!("extra tick at {rate}, frame {i}"));
                assert!(block.iter().all(|x| x.is_finite()));
                b += output.convert(&block).unwrap().len();
            }
            assert!(input.read_at(1, 1000).unwrap().is_none());
            assert!(b.abs_diff(rate as usize) < 64);
        }
    }
}
