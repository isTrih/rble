//! Clocked watchOS audio using the same Opus encoder and receive mixer as phones.
use super::{
    mixer::{Microphone, Mixer, TICK},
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
        atomic::{AtomicBool, AtomicU64, Ordering},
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
}

/// The two realtime endpoints never lock against each other, wait on the
/// worker, allocate, run the codec or touch the network. Each graph change
/// closes both gates before the next generation of PCM can be used.
pub struct Device {
    options: watch::Sender<Settings>,
    record: AtomicBool,
    play: AtomicBool,
    epoch: AtomicU64,
    input: Mutex<Option<Producer<Sample>>>,
    output: Mutex<Consumer<Sample>>,
    clock: Instant,
    wake: Notify,
    need_output: AtomicBool,
}

const CAPACITY: usize = 6 * TICK;

pub struct Worker {
    device: Arc<Device>,
    options: watch::Receiver<Settings>,
    output: Producer<Sample>,
}

impl Device {
    pub fn pair() -> (Arc<Self>, Worker) {
        let (tx, rx) = RingBuffer::new(CAPACITY);
        let (options, observe) = watch::channel(Settings {
            rate: 0,
            muted: true,
            deaf: false,
            epoch: 0,
        });
        let device = Arc::new(Self {
            options,
            input: Mutex::new(None),
            output: Mutex::new(rx),
            clock: Instant::now(),
            record: AtomicBool::new(false),
            play: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
            wake: Notify::new(),
            need_output: AtomicBool::new(false),
        });
        (
            device.clone(),
            Worker {
                device,
                options: observe,
                output: tx,
            },
        )
    }
    pub fn configure(&self, rate: u32, muted: bool, deaf: bool) {
        let rate = if (8000..=192000).contains(&rate) {
            rate
        } else {
            0
        };
        self.record.store(false, Ordering::Release);
        self.play.store(false, Ordering::Release);
        let epoch = self.epoch.fetch_add(1, Ordering::AcqRel) + 1;
        self.options.send_replace(Settings {
            rate,
            muted,
            deaf,
            epoch,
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
        if !self.play.load(Ordering::Acquire) {
            return;
        }
        let Ok(mut rx) = self.output.try_lock() else {
            return;
        };
        let epoch = self.epoch.load(Ordering::Acquire);
        let now = self.clock.elapsed().as_millis() as u32;
        for sample in output {
            while let Ok(v) = rx.pop() {
                if v.epoch == epoch && fresh(now, v.at_ms, MAX_AGE_MS) {
                    *sample = v.value;
                    break;
                }
            }
        }
        if rx.slots() < 2 * TICK && self.need_output.load(Ordering::Relaxed) {
            self.wake.notify_one();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub joined: bool,
    pub participants: u32,
    pub blocked: bool,
    pub udp: bool,
}

impl Worker {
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
        let mut mixer = Mixer::default();
        let mut seq = 0;
        let mut reader = None;
        let mut last = None;
        let mut state = None;
        let mut ready = false;
        let mut dirty = true;
        let mut wire = (true, false);
        let device = &self.device;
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
                    if mic.stop() && joined {
                        sender.send_captured(capture_epoch, roster.visit, seq, vec![], true, 0)?;
                        seq += 1;
                    }
                    if !can_play
                        || state.is_none_or(|s| s.0.rate != options.rate || s.3 != roster.visit)
                    {
                        mixer.clear();
                    }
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
            if device.epoch.load(Ordering::Acquire) == epoch {
                if let Some(input) = &mut reader {
                    for _ in 0..4 {
                        let Some(mut frame) = input.read(epoch)? else {
                            break;
                        };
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
                    }
                }
                if !mixer.silent() && last_mix.elapsed() > crate::voice::MAX_QUEUE_AGE {
                    mixer.discard_backlog();
                }
                while !mixer.silent() && self.output.slots() > CAPACITY - 2 * TICK {
                    last_mix = Instant::now();
                    let at_ms = device.clock.elapsed().as_millis() as u32;
                    for value in mixer.mix() {
                        let _ = self.output.push(Sample {
                            value,
                            epoch,
                            at_ms,
                        });
                    }
                }
                device.need_output.store(!mixer.silent(), Ordering::Relaxed);
            }
            tokio::select! {
                _ = &mut admission, if !ready => return Err(Error::Timeout),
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
