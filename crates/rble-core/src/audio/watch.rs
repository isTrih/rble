//! Clocked watchOS audio using the same Opus encoder and receive mixer as phones.
use super::{
    hum::Hum,
    mixer::{Microphone, Mixer, RATE, TICK},
    samples::{MAX_AGE_MS, Reader, Sample, fresh},
};
use crate::{
    Error, Result,
    voice::{Event, Voice},
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{Notify, watch};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Settings {
    rate: u32,
    muted: bool,
    deaf: bool,
    epoch: u64,
    route: u64,
}

/// The two realtime endpoints never lock against each other, wait on the
/// worker, allocate, run the codec or touch the network. Each graph change
/// closes both gates before the next generation of PCM can be used.
pub struct Device {
    options: watch::Sender<Settings>,
    record: AtomicBool,
    play: AtomicBool,
    epoch: AtomicU64,
    playback_epoch: AtomicU64,
    input: Mutex<Option<Producer<Sample>>>,
    output: Mutex<Consumer<Sample>>,
    clock: Instant,
    wake: Notify,
    need_output: AtomicBool,
    period: AtomicUsize,
    next_render_us: AtomicU64,
    short_reads: AtomicU64,
}

// AVAudioEngine may request more than 20 ms in a single pull. watchOS
// reports the real I/O duration but cannot be asked for a particular one.
const MAX_PERIOD: usize = 10 * TICK;
const CAPACITY: usize = MAX_PERIOD + 2 * TICK;

pub struct Worker {
    device: Arc<Device>,
    options: watch::Receiver<Settings>,
    output: Producer<Sample>,
    playback_epoch: u64,
}

impl Device {
    pub fn pair() -> (Arc<Self>, Worker) {
        let (tx, rx) = RingBuffer::new(CAPACITY);
        let (options, observe) = watch::channel(Settings {
            rate: 0,
            muted: true,
            deaf: false,
            epoch: 0,
            route: 0,
        });
        let device = Arc::new(Self {
            options,
            input: Mutex::new(None),
            output: Mutex::new(rx),
            clock: Instant::now(),
            record: AtomicBool::new(false),
            play: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
            playback_epoch: AtomicU64::new(0),
            wake: Notify::new(),
            need_output: AtomicBool::new(false),
            period: AtomicUsize::new(TICK),
            next_render_us: AtomicU64::new(0),
            short_reads: AtomicU64::new(0),
        });
        (
            device.clone(),
            Worker {
                device,
                options: observe,
                output: tx,
                playback_epoch: 0,
            },
        )
    }
    pub fn configure(&self, rate: u32, muted: bool, deaf: bool, output_frames: usize) {
        let rate = if (8000..=192000).contains(&rate) {
            rate
        } else {
            0
        };
        let previous = *self.options.borrow();
        if rate != previous.rate || deaf != previous.deaf {
            self.play.store(false, Ordering::Release);
            self.playback_epoch.fetch_add(1, Ordering::AcqRel);
            self.period
                .store(output_frames.clamp(TICK, MAX_PERIOD), Ordering::Relaxed);
            self.next_render_us.store(0, Ordering::Release);
        } else if muted == previous.muted {
            return;
        }
        self.record.store(false, Ordering::Release);
        let epoch = self.epoch.fetch_add(1, Ordering::AcqRel) + 1;
        self.options.send_replace(Settings {
            rate,
            muted,
            deaf,
            epoch,
            route: self.playback_epoch.load(Ordering::Acquire),
        });
    }
    pub fn capture(&self, input: &[f32], stride: usize) {
        let epoch = self.epoch.load(Ordering::Acquire);
        if !self.record.load(Ordering::Acquire) || !(1..=32).contains(&stride) {
            return;
        }
        let Ok(mut guard) = self.input.try_lock() else {
            return;
        };
        let Some(tx) = guard.as_mut() else {
            return;
        };
        let at_ms = self.clock.elapsed().as_millis() as u32;
        for value in input.iter().step_by(stride) {
            if tx
                .push(Sample {
                    value: *value,
                    at_ms,
                    epoch,
                })
                .is_err()
            {
                break;
            }
        }
        self.wake.notify_one();
    }
    pub fn render(&self, output: &mut [f32]) {
        output.fill(0.);
        if output.is_empty() {
            return;
        }
        let Ok(mut rx) = self.output.try_lock() else {
            return;
        };
        if !self.play.load(Ordering::Acquire) {
            let n = rx.slots();
            if let Ok(chunk) = rx.read_chunk(n) {
                chunk.commit_all();
            }
            return;
        }
        let epoch = self.playback_epoch.load(Ordering::Acquire);
        let elapsed = self.clock.elapsed();
        let now = elapsed.as_millis() as u32;
        let size = output.len().min(MAX_PERIOD);
        let period = self.period.fetch_max(size, Ordering::Relaxed).max(size);
        let limit = max_age_ms(period);
        self.next_render_us.store(
            elapsed.as_micros() as u64 + (size as u64 * 1_000_000 / u64::from(RATE)),
            Ordering::Release,
        );
        let mut written = 0;
        while written < output.len() {
            let n = rx.slots().min(output.len() - written);
            if n == 0 {
                break;
            }
            let Ok(chunk) = rx.read_chunk(n) else { break };
            for sample in chunk {
                if sample.epoch == epoch && fresh(now, sample.at_ms, limit) {
                    output[written] = sample.value;
                    written += 1;
                }
            }
        }
        if self.need_output.load(Ordering::Acquire) {
            if written < output.len() {
                self.short_reads.fetch_add(1, Ordering::Relaxed);
            }
            self.wake.notify_one();
        }
    }

    pub fn diagnostics(&self) -> (usize, u64) {
        (
            self.period.load(Ordering::Relaxed),
            self.short_reads.load(Ordering::Relaxed),
        )
    }
}

fn max_age_ms(period: usize) -> u32 {
    MAX_AGE_MS.max((period as u32 * 1_000).div_ceil(RATE) + 10)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub joined: bool,
    pub participants: u32,
    pub blocked: bool,
    pub udp: bool,
}

impl Worker {
    // Fill one native pull. Do not decode absent packets as losses simply
    // because the next large hardware request is still several ticks away.
    fn fill(&mut self, mixer: &mut Mixer, last_mix: &mut Instant) -> Option<Instant> {
        let device = &self.device;
        let target = device.period.load(Ordering::Relaxed);
        // Only the worker changes its active route. A concurrent configure()
        // must never give PCM from this mix the new route's generation.
        let epoch = self.playback_epoch;
        device.need_output.store(!mixer.silent(), Ordering::Release);
        while !mixer.silent() && self.output.slots() > CAPACITY - target {
            if mixer.waiting_for_audio() {
                let due = device
                    .next_render_us
                    .load(Ordering::Acquire)
                    .saturating_sub(3_000);
                let deadline = device.clock + Duration::from_micros(due);
                if Instant::now() < deadline {
                    return Some(deadline);
                }
            }
            *last_mix = Instant::now();
            let at_ms = device.clock.elapsed().as_millis() as u32;
            let Ok(block) = self.output.write_chunk_uninit(TICK) else {
                break;
            };
            block.fill_from_iter(mixer.mix().into_iter().map(|value| Sample {
                value,
                epoch,
                at_ms,
            }));
        }
        device.need_output.store(!mixer.silent(), Ordering::Release);
        None
    }

    pub async fn run(
        mut self,
        mut voice: Voice,
        channel: u32,
        update: impl Fn(Status),
    ) -> Result<()> {
        let mut roster = voice.roster();
        if !roster.channels.contains_key(&channel) {
            return Err(Error::Protocol);
        }
        let sender = voice.sender();
        // Never transmit into the server default on the way to the chosen room.
        sender.mute(true, false).await?;
        if roster.current().is_none_or(|u| u.channel != channel) {
            sender.join(channel).await?;
        }
        let admission = tokio::time::sleep(Duration::from_secs(8));
        tokio::pin!(admission);
        let mut mic = Microphone::with_bandwidth(sender.max_bandwidth())?;
        let mut hum = Hum::new();
        let mut mixer = Mixer::default();
        let mut seq = 0;
        let mut reader = None;
        let mut last = None;
        let mut state = None;
        let mut ready = false;
        let mut dirty = true;
        let mut wire = (true, false);
        let device = self.device.clone();
        let mut epoch = 0;
        let mut capture_epoch = sender.capture_epoch();
        let mut last_mix = Instant::now();
        loop {
            if dirty {
                dirty = false;
                let options = *self.options.borrow_and_update();
                let current = roster.current().ok_or(Error::Disconnected)?;
                let joined = current.channel == channel;
                if ready && !joined {
                    return Err(Error::Revoked);
                }
                ready |= joined;
                let status = Status {
                    joined,
                    participants: roster
                        .members
                        .values()
                        .filter(|m| m.channel == channel)
                        .count() as u32,
                    blocked: current.muted || current.suppressed || current.deafened,
                    udp: roster.udp,
                };
                if last != Some(status) {
                    last = Some(status);
                    update(status);
                }
                let can_play = joined && !current.deafened && !options.deaf && options.rate != 0;
                let can_record = can_play && !options.muted && !status.blocked;
                let send = (
                    options.muted || options.deaf || !joined || options.rate == 0,
                    options.deaf,
                );
                if send != wire {
                    sender.mute(send.0, send.1).await?;
                    wire = send;
                }
                let next = (options, can_record, can_play, roster.visit);
                if state != Some(next) {
                    device.record.store(false, Ordering::Release);
                    sender.invalidate_capture();
                    capture_epoch = sender.capture_epoch();
                    hum.reset();
                    if mic.stop() && joined {
                        sender.send_captured(capture_epoch, roster.visit, seq, vec![], true, 0)?;
                        seq += 1;
                    }
                    if state.is_some_and(|s| s.2 && (!can_play || s.3 != roster.visit))
                        && device.playback_epoch.load(Ordering::Acquire) == self.playback_epoch
                    {
                        // A server deafen or a channel change doesn't call configure().
                        device.play.store(false, Ordering::Release);
                        device.playback_epoch.fetch_add(1, Ordering::AcqRel);
                    }
                    if !can_play
                        || state.is_none_or(|s| s.0.route != options.route || s.3 != roster.visit)
                    {
                        mixer.clear();
                    }
                    self.playback_epoch = device.playback_epoch.load(Ordering::Acquire);
                    let (input, receive) = if can_record {
                        let (tx, mut rx) = Reader::new(options.rate)?;
                        rx.start = device.clock;
                        (Some(tx), Some(rx))
                    } else {
                        (None, None)
                    };
                    *device.input.lock().map_err(|_| Error::AudioDevice)? = input;
                    reader = receive;
                    epoch = options.epoch;
                    state = Some(next);
                    if epoch == device.epoch.load(Ordering::Acquire) {
                        device.play.store(can_play, Ordering::Release);
                        device.record.store(can_record, Ordering::Release);
                    }
                }
            }
            let mut retry_mix = None;
            if device.epoch.load(Ordering::Acquire) == epoch {
                if !mixer.silent()
                    && last_mix.elapsed().as_millis()
                        > u128::from(max_age_ms(device.period.load(Ordering::Relaxed)))
                {
                    mixer.discard_backlog();
                }
                retry_mix = self.fill(&mut mixer, &mut last_mix);
                if let Some(input) = &mut reader {
                    for tick in 1..=4 {
                        let Some(mut frame) = input.read(epoch)? else {
                            break;
                        };
                        hum.process(&mut frame);
                        if let Some(payload) = mic.encode(&mut frame, false)?
                            && epoch == device.epoch.load(Ordering::Acquire)
                        {
                            let end = payload.is_empty();
                            sender.send_captured(
                                capture_epoch,
                                roster.visit,
                                seq,
                                payload,
                                end,
                                mic.speech_db(),
                            )?;
                            seq += if end { 1 } else { mic.packet_ticks() };
                        }
                        // A large native input pull may contain more than
                        // four ticks. Yield to I/O, then drain the rest.
                        if tick == 4 {
                            device.wake.notify_one();
                        }
                    }
                }
            }
            tokio::select! {
                _ = &mut admission, if !ready => return Err(Error::Timeout),
                _ = async {
                    if let Some(at) = retry_mix { tokio::time::sleep_until(at.into()).await; }
                }, if retry_mix.is_some() => {}
                changed = self.options.changed() => { changed.map_err(|_| Error::Disconnected)?; dirty = true; }
                _ = device.wake.notified() => {}
                event = voice.next() => match event? {
                    Event::Changed => {
                        let next = voice.roster();
                        if ready && device.play.load(Ordering::Acquire) && next.heard_join(&roster) {
                            if mixer.silent() { last_mix = Instant::now(); }
                            mixer.joined();
                        }
                        roster = next;
                        dirty = true;
                    }
                    Event::Denied => return Err(Error::Revoked),
                    Event::Audio {packet, ..} => {
                        if device.play.load(Ordering::Acquire) {
                            if mixer.silent() { last_mix = Instant::now(); }
                            mixer.push(packet);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::Audio;

    fn packet(n: u64, mic: &mut Microphone) -> Audio {
        let mut pcm = std::array::from_fn(|i| {
            (std::f32::consts::TAU * 400. * i as f32 / RATE as f32).sin() * 0.25
        });
        Audio {
            sender_session: 1,
            frame_number: n,
            opus_data: mic.encode(&mut pcm, true).unwrap().unwrap(),
            ..Audio::default()
        }
    }

    #[test]
    fn watch_plays_whole_native_pulls_including_large_resampled_routes() {
        for frames in [240, 480, 512, 960, 1024, 1536, 2048, 4096] {
            let (device, mut worker) = Device::pair();
            device.configure(24_000, true, false, frames);
            worker.playback_epoch = device.options.borrow().route;
            device.play.store(true, Ordering::Release);
            let mut mixer = Mixer::default();
            let mut mic = Microphone::new().unwrap();
            let mut last = Instant::now();
            let mut produced = 0;
            let mut pcm = vec![0.; frames];
            for pull in 0..24 {
                let until = ((pull + 1) * frames).div_ceil(TICK) + 1;
                for n in produced..until {
                    mixer.push(packet(n as u64, &mut mic));
                }
                produced = until;
                worker.fill(&mut mixer, &mut last);
                device.render(&mut pcm);
                if pull * frames >= 3 * TICK {
                    assert!(
                        pcm.chunks_exact(120)
                            .all(|chunk| chunk.iter().any(|s| s.abs() > 0.01)),
                        "silent section at {frames} / {pull}"
                    );
                }
            }
            assert_eq!(device.diagnostics(), (frames.max(TICK), 0));
            assert_eq!(mixer.totals().concealed, 0);
        }
    }

    #[test]
    fn microphone_changes_preserve_playback_but_a_route_change_invalidates_it() {
        let (device, mut worker) = Device::pair();
        device.configure(RATE, true, false, TICK);
        worker.playback_epoch = device.options.borrow().route;
        device.play.store(true, Ordering::Release);
        let mut mixer = Mixer::default();
        mixer.joined();
        let mut last = Instant::now();
        worker.fill(&mut mixer, &mut last);
        device.configure(RATE, false, false, TICK);
        let mut pcm = [0.; TICK];
        device.render(&mut pcm);
        assert!(pcm.iter().any(|v| v.abs() > 0.001));
        worker.fill(&mut mixer, &mut last);
        device.configure(0, true, true, 0);
        device.configure(16_000, true, false, TICK);
        worker.fill(&mut mixer, &mut last);
        device.play.store(true, Ordering::Release);
        device.render(&mut pcm);
        assert_eq!(pcm, [0.; TICK]);
    }

    #[test]
    fn two_speakers_can_be_replenished_before_the_same_native_deadline() {
        let (device, mut worker) = Device::pair();
        device.configure(RATE, true, false, 8 * TICK);
        worker.playback_epoch = device.options.borrow().route;
        device.play.store(true, Ordering::Release);
        let mut mixer = Mixer::default();
        let mut mic = Microphone::new().unwrap();
        // The next native pull is far enough away to wait for speaker 2.
        device.next_render_us.store(2_000_000, Ordering::Release);
        let mut later = Vec::new();
        for n in 0..8 {
            let frame = packet(n, &mut mic);
            mixer.push(frame.clone());
            let other = Audio {
                sender_session: 2,
                ..frame
            };
            if n == 0 {
                mixer.push(other)
            } else {
                later.push(other)
            }
        }
        let mut last = Instant::now();
        assert!(worker.fill(&mut mixer, &mut last).is_some());
        for frame in later {
            mixer.push(frame);
        }
        assert!(worker.fill(&mut mixer, &mut last).is_none());
        let mut pcm = [0.; 8 * TICK];
        device.render(&mut pcm);
        assert!(pcm[7 * TICK..].iter().any(|s| s.abs() > 0.01));
        assert_eq!(mixer.totals().concealed, 0);
        assert_eq!(device.diagnostics().1, 0);
    }

    #[test]
    fn fresh_large_microphone_pulls_are_not_stalls() {
        let (mut tx, mut input) = Reader::new(RATE).unwrap();
        for _ in 0..4096 {
            assert!(
                tx.push(Sample {
                    value: 0.1,
                    at_ms: 100,
                    epoch: 2
                })
                .is_ok()
            );
        }
        for _ in 0..8 {
            assert_eq!(input.read_at(2, 101).unwrap(), Some([0.1; TICK]));
        }
        assert!(input.read_at(2, 101).unwrap().is_none());
        assert!(input.read_at(2, 200).unwrap().is_none());
    }
}
