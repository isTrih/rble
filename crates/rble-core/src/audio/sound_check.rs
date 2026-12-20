//! A three-second, local-only sound check. No network sender, session or
//! filesystem handle is accessible to this path. Drop closes both gates even
//! if the driver is still negotiating a device or the UI queue is full.
use super::{
    DEAF, Gate, Input, Meter, Output, Processor, RECORD, STOP,
    mixer::{Microphone, RATE, TICK},
};
use crate::{Error, Result};
use opus::{Channels, Decoder};
use serde::Serialize;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const TICKS: usize = 300;
const CAPTURE: u64 = RECORD | DEAF;
const END: u64 = STOP | DEAF;
const MAX_PHASE: Duration = Duration::from_secs(4);
static DEVICE: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundPhase {
    Recording,
    Playing,
    Complete,
    Quiet,
    InputError,
    OutputError,
    Timeout,
    CodecError,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct SoundProgress {
    pub phase: SoundPhase,
    pub progress: u8,
    pub level: u8,
}

pub struct SoundCheck {
    gate: Arc<Gate>,
    worker: thread::Thread,
}

impl SoundCheck {
    /// Call only after explicit user action and microphone authorization.
    /// The native devices stay on one worker and are never open together.
    pub fn start(
        denoise: bool,
        mut emit: impl FnMut(SoundProgress) + Send + 'static,
    ) -> Result<Self> {
        let gate = Arc::new(Gate(AtomicU64::new(CAPTURE)));
        let state = gate.clone();
        let worker = thread::Builder::new()
            .name("rble-sound-check".into())
            .spawn(move || {
                let mut phase = SoundPhase::Recording;
                let result = (|| {
                    // A slow device close must not create a second live recorder.
                    let _guard = DEVICE.try_lock().map_err(|_| Error::AudioDevice)?;
                    let clip = record(&state, denoise, &mut emit)?;
                    if !begin_playback(&state) {
                        return Err(Error::Disconnected);
                    }
                    phase = SoundPhase::Playing;
                    play(&state, &clip, &mut emit)?;
                    Ok(clip.finish())
                })();
                if state.0.swap(END, Ordering::AcqRel) & STOP == 0 {
                    let outcome = match result {
                        Ok(done) => done,
                        Err(Error::Timeout) => SoundPhase::Timeout,
                        Err(Error::Codec) => SoundPhase::CodecError,
                        Err(_) if phase == SoundPhase::Recording => SoundPhase::InputError,
                        Err(_) => SoundPhase::OutputError,
                    };
                    emit(SoundProgress {
                        phase: outcome,
                        progress: 100,
                        level: 0,
                    });
                }
            })?;
        Ok(Self {
            gate,
            worker: worker.thread().clone(),
        })
    }
}

impl Drop for SoundCheck {
    fn drop(&mut self) {
        self.gate.0.store(END, Ordering::Release);
        self.worker.unpark();
    }
}

fn begin_playback(gate: &Gate) -> bool {
    gate.0
        .compare_exchange(CAPTURE, 0, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

fn check(gate: &Gate, deadline: Instant, failed: bool) -> Result<()> {
    if gate.revision() & STOP != 0 {
        return Err(Error::Disconnected);
    }
    if failed {
        return Err(Error::AudioDevice);
    }
    if Instant::now() >= deadline {
        return Err(Error::Timeout);
    }
    Ok(())
}

// Switching from capture to playback can involve a slow device handoff.
// Give the clip its own deadline, with at most one second of setup credit.
// This never extends capture, adds buffering or affects a live voice stream.
fn playback_deadline(start: Instant, ready: Instant) -> Instant {
    ready.min(start + Duration::from_secs(1)) + MAX_PHASE
}

struct Clip {
    // Retain only Opus packets. Both cancellation and the normal end of
    // playback erase all retained bytes before the completion event.
    packets: Zeroizing<Vec<Vec<u8>>>,
    audible: usize,
}

impl Clip {
    fn new() -> Self {
        Self {
            packets: Zeroizing::new(Vec::with_capacity(TICKS)),
            audible: 0,
        }
    }

    fn push(
        &mut self,
        mic: &mut Microphone,
        filter: &mut Option<Processor>,
        mut frame: Zeroizing<[f32; TICK]>,
    ) -> Result<u8> {
        if self.packets.len() >= TICKS {
            return Err(Error::Codec);
        }
        if let Some(dsp) = filter {
            dsp.process(&mut frame, || [0.; TICK])?;
        }
        // Use the same low-delay Opus path. Force 10 ms packets even during
        // silence to keep the recorded duration and silence gaps intact.
        let bytes = mic.encode(&mut frame, true)?.ok_or(Error::Codec)?;
        self.packets.push(bytes);
        let level = meter(&frame);
        if level >= 25 {
            self.audible += 1;
        }
        Ok(level)
    }

    fn finish(self) -> SoundPhase {
        if self.audible < 10 {
            SoundPhase::Quiet
        } else {
            SoundPhase::Complete
        }
    }
}

// A bounded, logarithmic RMS meter. 0..100 represents -60..0 dBFS.
fn meter(samples: &[f32; TICK]) -> u8 {
    let power = samples.iter().map(|v| v * v).sum::<f32>() / TICK as f32;
    ((10. * power.max(1e-6).log10() + 60.) * (100. / 60.)).clamp(0., 100.) as u8
}

fn progress(
    phase: SoundPhase,
    tick: usize,
    level: u8,
    last: &mut Instant,
    emit: &mut impl FnMut(SoundProgress),
) {
    if tick == 0 || last.elapsed() >= Duration::from_millis(100) {
        *last = Instant::now();
        emit(SoundProgress {
            phase,
            progress: (tick * 100 / TICKS) as u8,
            level,
        });
    }
}

fn record(gate: &Arc<Gate>, denoise: bool, emit: &mut impl FnMut(SoundProgress)) -> Result<Clip> {
    let mut clip = Clip::new();
    let mut mic = Microphone::new()?;
    let mut filter = Processor::new(denoise, false);
    let deadline = Instant::now() + MAX_PHASE;
    check(gate, deadline, false)?;
    let (_stream, mut input) = Input::open("", gate.clone(), thread::current(), Arc::default())?;
    check(gate, deadline, input.failed())?;
    let mut last = Instant::now();
    progress(SoundPhase::Recording, 0, 0, &mut last, emit);
    while clip.packets.len() < TICKS {
        check(gate, deadline, input.failed())?;
        let Some(frame) = input.frame(CAPTURE)? else {
            thread::park_timeout(deadline.saturating_duration_since(Instant::now()));
            continue;
        };
        let level = clip.push(&mut mic, &mut filter, Zeroizing::new(frame))?;
        progress(
            SoundPhase::Recording,
            clip.packets.len(),
            level,
            &mut last,
            emit,
        );
    }
    Ok(clip)
}

fn play(gate: &Arc<Gate>, clip: &Clip, emit: &mut impl FnMut(SoundProgress)) -> Result<()> {
    let mut decoder = Decoder::new(RATE, Channels::Mono)?;
    let stats = Arc::new(Meter::default());
    let start = Instant::now();
    let open_deadline = start + MAX_PHASE;
    check(gate, open_deadline, false)?;
    let (_stream, mut output) = Output::open("", gate.clone(), thread::current(), stats.clone())?;
    check(gate, open_deadline, output.failed())?;
    let deadline = playback_deadline(start, Instant::now());
    let mut last = Instant::now();
    progress(SoundPhase::Playing, 0, 0, &mut last, emit);
    let mut pcm = Zeroizing::new([0.; TICK]);
    for (i, packet) in clip.packets.iter().enumerate() {
        while !output.needs_audio() {
            check(gate, deadline, output.failed())?;
            thread::park_timeout(deadline.saturating_duration_since(Instant::now()));
        }
        check(gate, deadline, output.failed())?;
        if decoder.decode_float(packet, &mut pcm[..], false)? != TICK {
            return Err(Error::Codec);
        }
        for sample in pcm.iter_mut() {
            *sample = sample.clamp(-1., 1.);
        }
        output.send(0, &pcm)?;
        progress(SoundPhase::Playing, i + 1, meter(&pcm), &mut last, emit);
    }
    while output.queued_samples() != 0 {
        check(gate, deadline, output.failed())?;
        thread::park_timeout(deadline.saturating_duration_since(Instant::now()));
    }
    // Let the last callback reach the DAC. Cancellation wakes this wait.
    let tail = Duration::from_micros(stats.output_us.load(Ordering::Relaxed).min(250_000) + 20_000);
    let end = Instant::now() + tail;
    // The last samples are already in the driver. Its bounded drain time
    // is not a stalled decoder. Keep checking cancellation and device loss.
    let deadline = deadline + tail;
    while Instant::now() < end {
        check(gate, deadline, output.failed())?;
        thread::park_timeout(end.saturating_duration_since(Instant::now()));
    }
    check(gate, deadline, output.failed())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic(tone: bool, denoise: bool) -> Clip {
        let mut clip = Clip::new();
        let mut mic = Microphone::new().unwrap();
        let mut filter = Processor::new(denoise, false);
        for tick in 0..TICKS {
            let frame = std::array::from_fn(|offset| {
                if !tone || !(30..230).contains(&tick) {
                    return 0.;
                }
                let seconds = (tick * TICK + offset) as f32 / RATE as f32;
                let pitch = 180. + 20. * seconds;
                0.18 * (seconds * std::f32::consts::TAU * pitch).sin()
            });
            assert!(
                clip.push(&mut mic, &mut filter, Zeroizing::new(frame))
                    .unwrap()
                    <= 100
            );
        }
        assert!(matches!(
            clip.push(&mut mic, &mut filter, Zeroizing::new([1.; TICK])),
            Err(Error::Codec)
        ));
        clip
    }

    #[test]
    fn three_seconds_of_opus_keep_gaps_and_report_low_input() {
        assert_eq!(meter(&[0.; TICK]), 0);
        assert_eq!(meter(&[1.; TICK]), 100);
        assert_eq!(synthetic(false, true).finish(), SoundPhase::Quiet);
        for filter in [false, true] {
            let clip = synthetic(true, filter);
            let mut decoder = Decoder::new(RATE, Channels::Mono).unwrap();
            let mut samples = [0.; TICK];
            let mut active = 0;
            assert_eq!(clip.packets.len() * TICK, 3 * RATE as usize);
            for (index, packet) in clip.packets.iter().enumerate() {
                assert_eq!(
                    decoder.decode_float(packet, &mut samples, false).unwrap(),
                    TICK
                );
                let level = meter(&samples);
                if !(30..=260).contains(&index) {
                    assert_eq!(level, 0);
                }
                if level > 25 {
                    active += 1;
                }
            }
            assert!(active > 150);
            assert_eq!(clip.finish(), SoundPhase::Complete);
        }
    }

    #[test]
    fn cancel_permanently_closes_capture_and_output_before_a_late_route_change() {
        let gate = Arc::new(Gate(AtomicU64::new(CAPTURE)));
        assert!(gate.recording() && gate.deaf());
        let check_handle = SoundCheck {
            gate: gate.clone(),
            worker: thread::current(),
        };
        drop(check_handle);
        assert!(!gate.recording() && gate.deaf());
        assert!(!begin_playback(&gate));
        assert!(matches!(
            check(&gate, Instant::now(), false),
            Err(Error::Disconnected)
        ));
        assert!(matches!(
            record(&gate, true, &mut |_| panic!("late input")),
            Err(Error::Disconnected)
        ));
        assert!(matches!(
            play(&gate, &Clip::new(), &mut |_| panic!("late output")),
            Err(Error::Disconnected)
        ));
    }

    #[test]
    fn device_handoff_does_not_consume_the_last_playback_frames() {
        let start = Instant::now();
        let ready = start + Duration::from_millis(270);
        let deadline = playback_deadline(start, ready);
        assert_eq!(deadline, ready + MAX_PHASE);
        assert!(ready + Duration::from_millis(3750) < deadline);
        assert_eq!(playback_deadline(start, start), start + MAX_PHASE);
        assert_eq!(
            playback_deadline(start, start + Duration::from_secs(3)),
            start + MAX_PHASE + Duration::from_secs(1)
        );
    }

    #[test]
    fn playback_transition_never_reopens_input_and_stalls_expire() {
        let gate = Arc::new(Gate(AtomicU64::new(CAPTURE)));
        assert!(begin_playback(&gate));
        assert!(!gate.recording() && !gate.deaf());
        assert!(!begin_playback(&gate));
        assert!(matches!(
            check(&gate, Instant::now(), false),
            Err(Error::Timeout)
        ));
        assert!(matches!(
            check(&gate, Instant::now() + MAX_PHASE, true),
            Err(Error::AudioDevice)
        ));
        drop(SoundCheck {
            gate: gate.clone(),
            worker: thread::current(),
        });
        assert!(gate.deaf());
    }

    #[test]
    #[ignore = "requires an available system output device, no microphone"]
    fn silent_check_playback() {
        let gate = Arc::new(Gate(AtomicU64::new(0)));
        let clip = synthetic(false, true);
        let mut events = Vec::new();
        let start = Instant::now();
        play(&gate, &clip, &mut |event| events.push(event)).unwrap();
        assert!((2.8..4.).contains(&start.elapsed().as_secs_f32()));
        assert!((20..=33).contains(&events.len()));
        assert!(
            events
                .iter()
                .all(|event| event.phase == SoundPhase::Playing && event.level == 0)
        );
        assert!(events.last().unwrap().progress >= 94);
    }
}
