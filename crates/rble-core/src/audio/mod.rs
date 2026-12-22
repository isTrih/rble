//! Native, bounded voice processing. A voice connection owns exactly one worker.
//! The UI receives state changes only. No rendering loop is tied to audio.
mod catch_up;
mod devices;
mod dsp;
mod hum;
pub mod mixer;
mod port;
mod samples;
mod sound_check;
use crate::{Error, Result, media::Audio, voice::VoiceSender};
pub use devices::{Devices, devices};
use devices::{Input, Output};
pub use dsp::Processor;
pub use mixer::VoiceQuality;
use mixer::{Microphone, Mixer};
use port::Port;
use serde::{Deserialize, Serialize};
pub use sound_check::{SoundCheck, SoundPhase, SoundProgress};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use tokio::sync::watch;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VoiceTuning {
    pub quality: VoiceQuality,
    pub low_cut: bool,
    pub listen_low_cut: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub tuning: VoiceTuning,
    pub input: String,
    pub output: String,
    pub muted: bool,
    pub deaf: bool,
    /// A headset safety pause must not replace the user's saved output mute.
    #[serde(skip_serializing)]
    pub temporary_deaf: bool,
    pub push_to_talk: bool,
    /// Platform clients select only shortcuts from their local allowlist.
    pub ptt_key: String,
    pub noise_suppression: bool,
    pub echo_cancellation: bool,
    pub join_sound: bool,
    #[serde(skip)]
    pub pressed: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            tuning: VoiceTuning::default(),
            muted: true,
            deaf: false,
            temporary_deaf: false,
            input: String::new(),
            output: String::new(),
            push_to_talk: false,
            ptt_key: String::new(),
            pressed: false,
            noise_suppression: true,
            echo_cancellation: true,
            join_sound: true,
        }
    }
}
impl Options {
    pub fn clear_safety_pause(&mut self) {
        if self.temporary_deaf {
            self.deaf = false;
            self.temporary_deaf = false;
        }
    }
    pub fn listen_only() -> Self {
        Self::default()
    }
    fn record(&self) -> bool {
        !self.muted && (!self.push_to_talk || self.pressed)
    }
    /// The Mumble protocol couples self-deafening with self-mute.
    /// Output-only mute stays local so a live microphone can still transmit.
    pub fn wire_mute(&self) -> (bool, bool) {
        (self.muted, self.muted && self.deaf)
    }
}
/// Feed at least one native callback. A worker producing 10 ms ticks must
/// not round a 10 or 20 ms device period up to a whole extra tick. Keep
/// headroom for callbacks shorter than the worker scheduling budget.
pub fn playback_target(rate: usize, callback: usize) -> usize {
    callback.clamp(rate / 200, rate / 20)
}
/// Up to 2.5 ms of an existing hardware period may be used to receive an
/// out-of-order frame before invoking PLC. Never increase the playout target
/// or wait for a short callback. The actual deadline also depends on cadence.
pub fn reorder_budget(rate: usize, callback: usize) -> Duration {
    if rate > 0 && callback >= rate.div_ceil(100) {
        Duration::from_micros(2500)
    } else {
        Duration::ZERO
    }
}
const RECORD: u64 = 1;
const DEAF: u64 = 2;
const STOP: u64 = 4;
const REFERENCE: u64 = 8;
// The high word identifies a room. A PTT change invalidates capture only.
const NEXT_ROOM: u64 = 1 << 32;
// Device changes must also discard any samples queued for the previous
// route, even when both device names are still "system default".
const NEXT_ROUTE: u64 = 1 << 52;
fn room(epoch: u64) -> u64 {
    epoch >> 32
}
struct Gate(AtomicU64);
impl Gate {
    fn revision(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }
    fn set(&self, opts: &Options) {
        let mut flags = if opts.deaf { DEAF } else { 0 };
        if opts.record() {
            flags |= RECORD;
            if !opts.deaf && opts.echo_cancellation {
                flags |= REFERENCE;
            }
        }
        // Writers hold Engine::settings. Invalidate pending playback as
        // well as capture when the user toggles the output gate.
        let old = self.revision();
        let step = if (old ^ flags) & DEAF != 0 {
            NEXT_ROOM
        } else {
            16
        };
        self.0
            .store((old & !15).wrapping_add(step) | flags, Ordering::Release);
    }
    // Only close gates. The room task must confirm a new configuration
    // before either direction is allowed to pass samples again.
    fn suspend(&self, current: &mut Options, silence_output: bool) -> bool {
        if !current.record() && (!silence_output || current.deaf) {
            return false;
        }
        if current.record() {
            current.push_to_talk = true;
            current.pressed = false;
        }
        current.deaf |= silence_output;
        self.set(current);
        true
    }
    #[cfg(test)]
    fn recording(&self) -> bool {
        self.revision() & RECORD != 0
    }
    #[cfg(test)]
    fn deaf(&self) -> bool {
        self.revision() & DEAF != 0
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize)]
pub struct Status {
    pub speaking: bool,
    pub input_error: bool,
    pub output_error: bool,
}

/// Per-call software playout counters across all speakers. No input samples,
/// peer addresses or device names are retained by the diagnostics layer.
#[derive(Clone, Copy, Default, Debug, Serialize)]
pub struct Playback {
    pub received_ms: u64,
    pub concealed_ms: u64,
    pub recovered_ms: u64,
    /// Driver timestamp estimates, independent of codec, mixer and network.
    pub input_us: Option<u64>,
    pub output_us: Option<u64>,
    pub input_callbacks: u64,
    pub output_callbacks: u64,
    /// Callbacks containing non-silent PCM at the driver boundary. No samples
    /// or levels leave the audio worker. A quiet room need not advance these.
    pub input_signal: u64,
    pub output_signal: u64,
    pub driver_xruns: u64,
    pub capture_overflows: u64,
    pub playback_shortages: u64,
    pub input_stalls: u64,
    pub output_stalls: u64,
    pub encode_overruns: u64,
    pub receive_queue_peak_us: u64,
}
#[derive(Default)]
struct Meter {
    received: AtomicU64,
    concealed: AtomicU64,
    shortened: AtomicU64,
    input_us: AtomicU64,
    output_us: AtomicU64,
    input_callbacks: AtomicU64,
    output_callbacks: AtomicU64,
    input_signal: AtomicU64,
    output_signal: AtomicU64,
    driver_xruns: AtomicU64,
    capture_overflows: AtomicU64,
    playback_shortages: AtomicU64,
    input_stalls: AtomicU64,
    output_stalls: AtomicU64,
    encode_overruns: AtomicU64,
    receive_queue_peak_us: AtomicU64,
}
impl Meter {
    fn record(&self, t: mixer::Totals) {
        self.received.store(t.received, Ordering::Relaxed);
        self.concealed.store(t.concealed, Ordering::Relaxed);
        self.shortened.store(t.shortened, Ordering::Relaxed);
    }
    fn snapshot(&self) -> Playback {
        let delay = |v: &AtomicU64| match v.load(Ordering::Relaxed) {
            0 => None,
            us => Some(us),
        };
        Playback {
            input_us: delay(&self.input_us),
            output_us: delay(&self.output_us),
            input_callbacks: self.input_callbacks.load(Ordering::Relaxed),
            output_callbacks: self.output_callbacks.load(Ordering::Relaxed),
            input_signal: self.input_signal.load(Ordering::Relaxed),
            output_signal: self.output_signal.load(Ordering::Relaxed),
            driver_xruns: self.driver_xruns.load(Ordering::Relaxed),
            capture_overflows: self.capture_overflows.load(Ordering::Relaxed),
            playback_shortages: self.playback_shortages.load(Ordering::Relaxed),
            input_stalls: self.input_stalls.load(Ordering::Relaxed),
            output_stalls: self.output_stalls.load(Ordering::Relaxed),
            encode_overruns: self.encode_overruns.load(Ordering::Relaxed),
            receive_queue_peak_us: self.receive_queue_peak_us.load(Ordering::Relaxed),
            received_ms: self.received.load(Ordering::Relaxed) * 10,
            concealed_ms: self.concealed.load(Ordering::Relaxed) * 10,
            recovered_ms: self.shortened.load(Ordering::Relaxed) / (mixer::RATE as u64 / 1000),
        }
    }
}

#[derive(Clone)]
struct Settings {
    options: Options,
    visit: u64,
}

pub struct Engine {
    meter: Arc<Meter>,
    sender: VoiceSender,
    gate: Arc<Gate>,
    settings: Arc<Mutex<Settings>>,
    packets: mpsc::SyncSender<(u64, Instant, Option<Audio>)>,
    levels: watch::Sender<BTreeMap<u32, u16>>,
    tuning: watch::Sender<VoiceTuning>,
    worker: thread::JoinHandle<()>,
    status: watch::Receiver<Status>,
}
impl Engine {
    pub fn start(sender: VoiceSender, visit: u64, initial: Options) -> Result<Self> {
        let gate = Arc::new(Gate(AtomicU64::new(0)));
        gate.set(&initial);
        let (tuning, tuning_rx) = watch::channel(initial.tuning);
        let settings = Arc::new(Mutex::new(Settings {
            options: initial,
            visit,
        }));
        let (packets, rx) = mpsc::sync_channel(96);
        let (tx, status) = watch::channel(Status::default());
        let (levels, changes) = watch::channel(BTreeMap::new());
        let meter = Arc::new(Meter::default());
        let run = Worker {
            meter: meter.clone(),
            levels: changes,
            tuning: tuning_rx,
            gate: gate.clone(),
            settings: settings.clone(),
            rx,
            tx,
            sender: sender.clone(),
        };
        let worker = thread::Builder::new()
            .name("rble-audio".into())
            .spawn(move || run.run())
            .map_err(|_| Error::AudioDevice)?;
        Ok(Self {
            meter,
            sender,
            gate,
            settings,
            packets,
            levels,
            tuning,
            worker,
            status,
        })
    }
    pub fn configure(&self, options: Options) {
        if let Ok(mut settings) = self.settings.lock() {
            let current = &mut settings.options;
            // These controls need no device reset, DSP restart, packet flush
            // or output interruption. Only the audio worker owns the encoder.
            if current.tuning != options.tuning {
                current.tuning = options.tuning;
                self.tuning.send_replace(options.tuning);
                self.worker.thread().unpark();
            }
            if *current == options {
                return;
            }
            if current.output != options.output {
                self.gate.0.fetch_add(NEXT_ROOM, Ordering::AcqRel);
            }
            *current = options;
            self.gate.set(current);
            self.sender.invalidate_capture();
            self.worker.thread().unpark();
        }
    }
    /// Immediately cut off recording and invalidate queued speech. This is
    /// safe to call directly on a key-up, even if the control task is still
    /// waiting for a server reply. Keep the native input warm for the next
    /// press. Only a subsequent configure() can reopen the gate.
    pub fn suspend_capture(&self) {
        self.suspend(false);
    }
    /// Close the playback gate as well on a headset disconnect, output
    /// mute or leave. Pending device samples belong to the old output epoch.
    pub fn suspend(&self, silence_output: bool) {
        if let Ok(mut settings) = self.settings.lock() {
            if self.gate.suspend(&mut settings.options, silence_output) {
                self.worker.thread().unpark();
            }
            // An encoded packet may already be waiting on the socket task
            // even when recording has stopped.
            self.sender.invalidate_capture();
        }
    }
    pub fn switch_channel(&self, visit: u64) {
        self.invalidate(NEXT_ROOM, Some(visit));
    }
    pub fn reopen_devices(&self) {
        self.invalidate(NEXT_ROUTE, None);
    }
    fn invalidate(&self, step: u64, visit: Option<u64>) {
        if let Ok(mut settings) = self.settings.lock() {
            if let Some(visit) = visit {
                settings.visit = visit;
            }
            self.gate.0.fetch_add(step, Ordering::AcqRel);
            self.sender.invalidate_capture();
            self.worker.thread().unpark();
        }
    }
    pub fn set_levels(&self, levels: BTreeMap<u32, u16>) {
        self.levels.send_replace(levels);
        self.worker.thread().unpark();
    }
    pub fn receive(&self, at: Instant, packet: Audio) {
        self.enqueue(at, Some(packet));
    }
    pub fn joined(&self) {
        self.enqueue(Instant::now(), None);
    }
    fn enqueue(&self, at: Instant, packet: Option<Audio>) {
        let epoch = self.gate.revision();
        if epoch & DEAF != 0 {
            return;
        }
        match self.packets.try_send((room(epoch), at, packet)) {
            Ok(()) => self.worker.thread().unpark(),
            Err(mpsc::TrySendError::Full((_, _, Some(_)))) => self.sender.receive_drops(1),
            Err(_) => {}
        }
    }
    pub fn playback(&self) -> Playback {
        let mut stats = self.meter.snapshot();
        let revision = self.gate.revision();
        let status = self.status.borrow();
        if revision & RECORD == 0 || status.input_error {
            stats.input_us = None;
        }
        if revision & DEAF != 0 || status.output_error {
            stats.output_us = None;
        }
        stats
    }
    pub fn status(&self) -> watch::Receiver<Status> {
        self.status.clone()
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        // Silence synchronously, tear down native streams on their owner thread.
        self.gate.0.store(STOP | DEAF, Ordering::Release);
        self.sender.invalidate_capture();
        self.worker.thread().unpark();
    }
}

// The dedicated mixer owns this registration for its lifetime. Native
// device owners, network tasks and the UI retain their normal priorities.
// Audio continues at ordinary priority when the OS declines the request.
#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
struct Scheduling(Option<audio_thread_priority::RtPriorityHandle>);
#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
impl Scheduling {
    fn for_mixer() -> Self {
        Self(
            audio_thread_priority::promote_current_thread_to_real_time(
                mixer::TICK as u32,
                mixer::RATE,
            )
            .ok(),
        )
    }
}
#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
impl Drop for Scheduling {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            let _ = audio_thread_priority::demote_current_thread_from_real_time(handle);
        }
    }
}

struct Worker {
    meter: Arc<Meter>,
    gate: Arc<Gate>,
    settings: Arc<Mutex<Settings>>,
    rx: mpsc::Receiver<(u64, Instant, Option<Audio>)>,
    levels: watch::Receiver<BTreeMap<u32, u16>>,
    tuning: watch::Receiver<VoiceTuning>,
    tx: watch::Sender<Status>,
    sender: VoiceSender,
}

// Device callbacks can stop independently of the network and each other.
// A fresh packet or a wake-up alone does not advance the playback clock.
fn stalled(last: &mut Option<Instant>, now: Instant) -> bool {
    last.take_if(|at| now.saturating_duration_since(*at) > crate::voice::MAX_QUEUE_AGE)
        .is_some()
}

impl Worker {
    fn run(mut self) {
        let mut mixer = Mixer::default();
        let mut bandwidth = self.sender.max_bandwidth();
        let mut tuning = *self.tuning.borrow_and_update();
        let mut mic = Microphone::with_quality(bandwidth, tuning.quality).ok();
        let mut mic_cut = dsp::LowCut::new();
        let mut listen_cut = dsp::LowCut::new();
        let mut dsp = None;
        let mut revision = 0;
        let mut visit = 0;
        let mut opts = Options::listen_only();
        let gate = self.gate.clone();
        let meter = self.meter.clone();
        #[cfg(not(target_os = "ios"))]
        let (mut input, mut output) = {
            let recorder = gate.clone();
            let capture_meter = meter.clone();
            let output = Port::new("rble-output", move |name, worker| {
                Output::open(name, gate.clone(), worker, meter.clone())
            });
            let input = Port::new("rble-input", move |name, worker| {
                Input::open(name, recorder.clone(), worker, capture_meter.clone())
            });
            (input, output)
        };
        #[cfg(target_os = "ios")]
        let (mut driver, mut input, mut output) = (
            Port::new("rble-ios-io", move |mode, worker| {
                devices::ios::open(mode, gate.clone(), worker, meter.clone())
            }),
            port::paired::Side::<Input>::new(),
            port::paired::Side::<Output>::new(),
        );
        #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
        let _scheduling = Scheduling::for_mixer();
        // On Android/Linux, PRIO_PROCESS with id 0 targets this thread. Use
        // Android's audio nice value, never require real-time privileges.
        #[cfg(target_os = "android")]
        let _ = rustix::process::setpriority_process(None, -16);
        let mut seq = 0;
        let mut status = Status::default();
        let mut last_input = None;
        let mut last_mix = None;
        loop {
            let capture_epoch = self.sender.capture_epoch();
            let next = self.gate.revision();
            if next & STOP != 0 {
                break;
            }
            let now = Instant::now();
            let mut reset = next != revision;
            let mut new_input = false;
            let mut new_output = false;
            let previous_visit = visit;
            if reset {
                let Ok(Settings {
                    options: settings,
                    visit: confirmed,
                }) = self.settings.lock().map(|v| v.clone())
                else {
                    break;
                };
                if self.gate.revision() != next {
                    continue;
                }
                visit = confirmed;
                if room(next) != room(revision) {
                    mixer.clear();
                    if let Some(playback) = &mut output.stream {
                        playback.reset_filters();
                    }
                }
                if settings.deaf {
                    mixer.clear();
                }
                let reopen = revision == 0 || next / NEXT_ROUTE != revision / NEXT_ROUTE;
                new_input = reopen || settings.input != opts.input || settings.muted != opts.muted;
                new_output = reopen || settings.output != opts.output || settings.deaf != opts.deaf;
                opts = settings;
                revision = next;
            }
            #[cfg(not(target_os = "ios"))]
            {
                if output.stream.as_ref().is_some_and(Output::failed) {
                    output.lost(now);
                    mixer.clear();
                    reset = true;
                }
                if input.stream.as_ref().is_some_and(Input::failed) {
                    input.lost(now);
                    reset = true;
                }
                reset |= output.update(now, !opts.deaf, new_output, &opts.output);
                reset |= input.update(now, !opts.muted, new_input, &opts.input);
            }
            #[cfg(target_os = "ios")]
            {
                reset |= port::paired::update(
                    &mut driver,
                    &mut input,
                    &mut output,
                    now,
                    new_input || new_output,
                    !opts.muted,
                    !opts.deaf,
                );
            }
            if stalled(&mut last_mix, now) && !mixer.silent() {
                self.meter.output_stalls.fetch_add(1, Ordering::Relaxed);
                // Drop queued old words before draining new socket arrivals.
                self.sender.receive_drops(mixer.discard_backlog());
                listen_cut.reset();
                if let Some(playback) = &mut output.stream {
                    playback.reset_filters();
                }
            }
            if stalled(&mut last_input, now)
                && let Some(capture) = &mut input.stream
            {
                self.meter.input_stalls.fetch_add(1, Ordering::Relaxed);
                // A 20/40 ms packet and the DSP may still hold pre-stall PCM.
                capture.reset_filter();
                reset = true;
            }
            if self.tuning.has_changed().unwrap_or(false) {
                let next = *self.tuning.borrow_and_update();
                if next.quality != tuning.quality
                    && let Some(encoder) = mic.as_mut()
                    && encoder.tune(next.quality).is_err()
                {
                    mic = Microphone::with_quality(bandwidth, next.quality).ok();
                }
                tuning = next;
            }
            let limit = self.sender.max_bandwidth();
            if reset || limit != bandwidth {
                if mic.as_mut().is_some_and(Microphone::stop) && visit == previous_visit {
                    let _ =
                        self.sender
                            .send_captured(capture_epoch, visit, seq, Vec::new(), true, 0);
                    seq += 1;
                }
                if limit != bandwidth {
                    bandwidth = limit;
                    mic = Microphone::with_quality(limit, tuning.quality).ok();
                }
            }
            // A codec budget change does not alter the device or echo path.
            // Keep the adaptive filter converged while changing packet size.
            if reset {
                mic_cut.reset();
                listen_cut.reset();
                last_input = None;
                dsp = if opts.record() && input.stream.is_some() {
                    dsp::Processor::new(
                        opts.noise_suppression,
                        opts.echo_cancellation && output.stream.is_some(),
                    )
                } else {
                    None
                };
            }
            if self.levels.has_changed().unwrap_or(false) {
                mixer.set_levels(self.levels.borrow_and_update().clone());
            }
            for (channel, at, packet) in self.rx.try_iter().take(96) {
                if output.stream.is_some() && channel == room(revision) {
                    let delay = at.elapsed();
                    let Some(packet) = packet else {
                        if opts.join_sound && !opts.deaf && delay <= crate::voice::MAX_QUEUE_AGE {
                            mixer.joined();
                        }
                        continue;
                    };
                    self.meter
                        .receive_queue_peak_us
                        .fetch_max(delay.as_micros() as u64, Ordering::Relaxed);
                    if delay <= crate::voice::MAX_QUEUE_AGE {
                        mixer.push(packet);
                    } else {
                        self.sender.receive_drops(1);
                    }
                }
            }
            let mut retry_mix = None;
            if let Some(playback) = output.stream.as_mut() {
                playback.set_active(!mixer.silent());
                while playback.needs_audio() && !mixer.silent() {
                    if mixer.pending_packet()
                        && let Some(until) = playback.deadline()
                    {
                        retry_mix = Some(until);
                        break;
                    }
                    let mut block = mixer.mix();
                    listen_cut.apply(&mut block, tuning.listen_low_cut, false);
                    last_mix = Some(now);
                    self.meter.record(mixer.totals());
                    if playback.send(revision, &block).is_err() {
                        output.lost(now);
                        mixer.clear();
                        break;
                    }
                }
            }
            if mixer.silent()
                && let Some(playback) = output.stream.as_mut()
            {
                playback.set_active(false);
            }
            if mixer.silent() {
                listen_cut.reset();
                last_mix = None;
            } else {
                // A stopped output can have a full ring even before the first mix.
                last_mix.get_or_insert(now);
            }
            if opts.record()
                && let (Some(capture), Some(mic)) = (&mut input.stream, &mut mic)
            {
                let mut transmit = || -> Result<()> {
                    // Limit each pass so an overloaded device cannot starve playback.
                    for _ in 0..4 {
                        if self.gate.revision() != revision {
                            break;
                        }
                        let Some(mut frame) = capture.frame(revision)? else {
                            break;
                        };
                        last_input = Some(now);
                        let processing = Instant::now();
                        if let Some(processor) = &mut dsp {
                            processor.process(&mut frame, || {
                                output
                                    .stream
                                    .as_mut()
                                    .map_or([0.; mixer::TICK], |playback| {
                                        playback.reference(revision)
                                    })
                            })?;
                        }
                        if self.gate.revision() != revision {
                            break;
                        }
                        mic_cut.apply(&mut frame, tuning.low_cut, opts.noise_suppression);
                        if let Some(payload) = mic.encode(&mut frame, opts.push_to_talk)?
                            && self.gate.revision() == revision
                        {
                            let last = payload.is_empty();
                            self.sender.send_captured(
                                capture_epoch,
                                visit,
                                seq,
                                payload,
                                last,
                                mic.speech_db(),
                            )?;
                            seq += if last { 1 } else { mic.packet_ticks() };
                        }
                        if processing.elapsed() >= Duration::from_millis(10) {
                            self.meter.encode_overruns.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    Ok(())
                };
                if transmit().is_err() {
                    input.lost(now);
                    if mic.stop() {
                        let _ = self.sender.send_captured(
                            capture_epoch,
                            visit,
                            seq,
                            Vec::new(),
                            true,
                            0,
                        );
                        seq += 1;
                    }
                }
            }
            let new = Status {
                speaking: opts.record() && mic.as_ref().is_some_and(Microphone::active),
                input_error: !opts.muted && (input.unavailable() || mic.is_none()),
                output_error: !opts.deaf && output.unavailable(),
            };
            if status != new {
                status = new;
                self.tx.send_replace(status);
            }
            if let Some(until) = retry_mix {
                // Incoming packets, PTT and capture can wake us sooner.
                // The next callback never blocks and capture runs first.
                let remaining = until.saturating_duration_since(Instant::now());
                if !remaining.is_zero() {
                    thread::park_timeout(remaining);
                }
                if let Some(playback) = output.stream.as_mut() {
                    playback.check_wakeup(until);
                }
            } else if !mixer.silent() {
                // The output callback normally wakes us. This is a stalled-device watchdog.
                thread::park_timeout(Duration::from_millis(100));
            } else if let Some(deadline) = input.retry.into_iter().chain(output.retry).min() {
                thread::park_timeout(deadline.saturating_duration_since(Instant::now()));
            } else {
                // Device callbacks and incoming commands wake us on demand.
                thread::park();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_device_stall_expires_once_and_does_not_reset_the_other_clock() {
        let start = Instant::now();
        let mut capture = Some(start);
        let mut playback = Some(start + Duration::from_millis(40));
        let limit = start + crate::voice::MAX_QUEUE_AGE;
        assert!(!stalled(&mut capture, limit));
        let resume = limit + Duration::from_millis(1);
        assert!(stalled(&mut capture, resume));
        assert!(!stalled(&mut capture, resume));
        assert!(!stalled(&mut playback, resume));
        assert!(stalled(&mut playback, resume + Duration::from_millis(40)));
    }

    #[test]
    fn one_period_is_enough_for_large_callbacks() {
        for rate in [16_000, 44_100, 48_000, 96_000] {
            for ms in [5, 10, 20] {
                let callback = rate * ms / 1000;
                assert_eq!(playback_target(rate, callback), callback);
            }
            assert_eq!(playback_target(rate, 1), rate / 200);
            assert_eq!(playback_target(rate, rate), rate / 20);
        }
    }
    #[test]
    fn emergency_silence_invalidates_output_even_with_the_mic_already_off() {
        for muted in [true, false] {
            let gate = Gate(AtomicU64::new(0));
            let original = Options {
                muted,
                ..Options::default()
            };
            let mut current = original.clone();
            gate.set(&current);
            let playing = room(gate.revision());
            assert_eq!(gate.suspend(&mut current, false), !muted);
            assert!(!gate.recording() && !gate.deaf());
            assert_eq!(room(gate.revision()), playing);
            assert!(gate.suspend(&mut current, true));
            let silent = gate.revision();
            assert!(gate.deaf() && !gate.recording());
            assert_ne!(room(silent), playing);
            assert!(!gate.suspend(&mut current, false));
            assert!(!gate.suspend(&mut current, true));
            assert_eq!(gate.revision(), silent);
            gate.set(&original);
            assert_ne!(room(gate.revision()), playing);
            assert!(!gate.deaf());
            assert_eq!(gate.recording(), !muted);
        }
    }

    #[test]
    fn mute_and_ptt_never_share_capture_epochs() {
        let gate = Gate(AtomicU64::new(0));
        let mut opts = Options::listen_only();
        gate.set(&opts);
        assert!(!gate.recording());
        opts.muted = false;
        opts.push_to_talk = true;
        gate.set(&opts);
        assert!(!gate.recording());
        opts.pressed = true;
        gate.set(&opts);
        let active = gate.revision();
        assert!(gate.recording());
        opts.pressed = false;
        gate.set(&opts);
        assert!(!gate.recording());
        opts.pressed = true;
        gate.set(&opts);
        assert_ne!(gate.revision(), active);
        assert_eq!(room(gate.revision()), room(active));
        opts.deaf = true;
        gate.set(&opts);
        assert!(gate.deaf() && gate.recording());
        assert_ne!(room(gate.revision()), room(active));
        assert_eq!(opts.wire_mute(), (false, false));
        assert_eq!(gate.revision() & REFERENCE, 0);
        opts.muted = true;
        gate.set(&opts);
        assert!(gate.deaf() && !gate.recording());
        assert_eq!(opts.wire_mute(), (true, true));
    }
}
