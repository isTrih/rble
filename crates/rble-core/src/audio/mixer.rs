//! The wire clock advances once per 10 ms at 48 kHz. Buffer each speaker
//! independently so a late peer never stalls anyone else.
use super::catch_up::CatchUp;
use crate::{Result, media::Audio};
use opus::{Application, Bitrate, Channels, Decoder, Encoder, SoftClip};
use std::{
    collections::{BTreeMap, HashMap},
    num::NonZeroUsize,
    time::{Duration, Instant},
};

pub const RATE: u32 = 48_000;
pub const TICK: usize = 480;
pub const FRAME: usize = TICK;
const PREBUFFER: u8 = 2;
// Save a tick on the next talkspurt only after a full second in which
// every next 10 ms frame was already waiting at decode time. Consecutive
// short callouts can contribute to the same second of evidence.
const SPARE_TICKS: u8 = 100;
// Allow fresh clock corrections after a second of clean decodes. Small
// surpluses need two such seconds before a time-scale adjustment.
const CLEAN_TICKS: u8 = 100;
const RECENT: Duration = Duration::from_secs(15);
const MAX_DELAY: u64 = 16;
const MAX_SPEAKERS: usize = 24;
// Normally require 600 ms of buffered speech after a gap. When at least
// 40 ms of extra playout delay has accumulated, a full, ordered reserve
// can use the normal 180 ms adjustment interval right from the first cut.
const STABLE_TICKS: u8 = 60;
const ADJUST_INTERVAL: u8 = 18;

/// Opus payload targets, never a replacement for the relay's wire limit.
/// Lowering the target alone must not add packetization or codec delay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceQuality {
    Economy,
    #[default]
    Balanced,
    High,
}
impl VoiceQuality {
    pub fn kbps(self) -> u32 {
        match self {
            Self::Economy => 32,
            Self::Balanced => 48,
            Self::High => 64,
        }
    }
}

pub struct Microphone {
    budget: u32,
    encoder: Encoder,
    speech_power: f32,
    peak: f32,
    packet_ticks: usize,
    pending: [f32; TICK * 4],
    used: usize,
    limit: usize,
    previous: f32,
    filtered: f32,
    hangover: usize,
    active: bool,
}
impl Microphone {
    pub fn new() -> Result<Self> {
        Self::with_bandwidth(0)
    }
    pub fn with_bandwidth(max_bps: u32) -> Result<Self> {
        Self::with_quality(max_bps, VoiceQuality::High)
    }
    pub fn with_quality(max_bps: u32, quality: VoiceQuality) -> Result<Self> {
        // The native relay charges 32 bytes for each packet before Opus.
        // Use 10 ms normally. Only amortize headers if the server limits us.
        let ticks = match max_bps {
            0 | 56_000.. => 1,
            30_000.. => 2,
            _ => 4,
        };
        let (budget, limit) = if max_bps == 0 {
            (64_000, 512)
        } else {
            let budget = (max_bps / 10 * 9)
                .saturating_sub(25_600 / ticks)
                .clamp(6_000, 64_000);
            let limit = (max_bps / 100 * ticks * 97 / 800)
                .saturating_sub(32)
                .clamp(2, 512);
            (budget, limit)
        };
        let voice = budget < 40_000;
        let mut encoder = Encoder::new(
            RATE,
            Channels::Mono,
            if voice {
                Application::Voip
            } else {
                Application::LowDelay
            },
        )?;
        encoder.set_vbr_constraint(true)?;
        if voice {
            encoder.set_inband_fec(true)?;
            encoder.set_packet_loss_perc(5)?;
        }
        let mut mic = Self {
            budget,
            encoder,
            speech_power: 0.,
            peak: 0.,
            packet_ticks: ticks as usize,
            pending: [0.; TICK * 4],
            used: 0,
            limit: limit as usize,
            previous: 0.,
            filtered: 0.,
            hangover: 0,
            active: false,
        };
        mic.tune(quality)?;
        Ok(mic)
    }

    pub fn tune(&mut self, quality: VoiceQuality) -> Result<()> {
        let target = self.budget.min(quality.kbps() * 1000);
        self.encoder.set_bitrate(Bitrate::Bits(target as i32))?;
        // Keep the encoder state, FEC, server-derived packet size and sequence.
        self.encoder.set_complexity(match quality {
            VoiceQuality::Economy => 4,
            VoiceQuality::Balanced => 5,
            VoiceQuality::High => 6,
        })?;
        Ok(())
    }

    /// PTT and mute gates precede the encoder. Never encode held-over samples
    /// when the user releases PTT, mutes, or switches the input device.
    pub fn stop(&mut self) -> bool {
        self.previous = 0.;
        self.filtered = 0.;
        self.speech_power = 0.;
        self.peak = 0.;
        self.finish()
    }

    /// Negative dBFS as a positive magnitude. Also reserve 2 dB of peak
    /// headroom at the managed server's -20 dBFS target. No PCM is retained.
    pub fn speech_db(&self) -> u32 {
        if self.speech_power == 0. {
            return 0;
        }
        let power = self.speech_power.max(self.peak * self.peak * 0.015849);
        (-10. * power.log10()).round().clamp(1., 42.) as u32
    }
    // Automatic silence ends an Opus talkspurt, but the microphone is
    // still live. Resetting the DC blocker would turn a fixed input bias
    // into a new transient on the very next frame.
    fn finish(&mut self) -> bool {
        if self.used > 0 || (self.active && self.packet_ticks > 1) {
            self.pending[..self.packet_ticks * TICK].fill(0.);
        }
        self.used = 0;
        self.hangover = 0;
        let active = std::mem::take(&mut self.active);
        if active {
            let _ = self.encoder.reset_state();
        }
        active
    }
    pub fn packet_ticks(&self) -> u64 {
        self.packet_ticks as u64
    }
    pub fn lookahead(&mut self) -> Result<usize> {
        Ok(self.encoder.get_lookahead()? as usize)
    }
    pub fn active(&self) -> bool {
        self.active
    }

    /// Some(empty) is the end marker, None means complete silence.
    pub fn encode(
        &mut self,
        samples: &mut [f32; FRAME],
        push_to_talk: bool,
    ) -> Result<Option<Vec<u8>>> {
        let mut energy = 0f32;
        let mut peak = 0f32;
        for sample in samples.iter_mut() {
            let x = if sample.is_finite() {
                sample.clamp(-1., 1.)
            } else {
                0.
            };
            // Block DC / very low frequency rumble before voice activity detection.
            self.filtered = x - self.previous + 0.992 * self.filtered;
            self.previous = x;
            *sample = self.filtered.clamp(-1., 1.);
            energy += *sample * *sample;
            peak = peak.max(sample.abs());
        }
        if self.filtered.abs() < 1e-18 {
            self.filtered = 0.;
        }
        let power = energy / FRAME as f32;
        if power > 0.0000631 {
            // Rapid attack and gradual release. Do not boost silence, PTT
            // room tone or a pause in the talkspurt.
            let weight = if self.speech_power == 0. {
                1.
            } else if power > self.speech_power {
                0.20
            } else {
                0.012
            };
            self.speech_power += (power - self.speech_power) * weight;
            self.peak = peak.max(self.peak * 0.99);
        }
        if push_to_talk || power > 0.0000631 {
            // -42 dBFS
            self.hangover = 20;
        } else if self.hangover > 0 {
            self.hangover -= 1;
        } else {
            return Ok(self.finish().then(Vec::new));
        }
        let mut bytes = [0u8; 512];
        let pcm = if self.packet_ticks == 1 {
            &samples[..]
        } else {
            self.pending[self.used..self.used + TICK].copy_from_slice(samples);
            self.used += TICK;
            if self.used < self.packet_ticks * TICK {
                return Ok(None);
            }
            self.used = 0;
            &self.pending[..self.packet_ticks * TICK]
        };
        let len = self.encoder.encode_float(pcm, &mut bytes[..self.limit])?;
        self.active = true;
        Ok(Some(bytes[..len].to_vec()))
    }
}

/// Software playout across talkers. Startup silence is excluded.
#[derive(Default, Clone, Copy, Debug)]
pub struct Totals {
    /// Decoded original audio, in 10 ms ticks.
    pub received: u64,
    /// Decoder PLC and in-band FEC, in 10 ms ticks.
    pub concealed: u64,
    /// Samples removed by pitch-preserving catch-up at 48 kHz.
    pub shortened: u64,
    /// Only the single-speaker driver test needs to match a concealment
    /// against the actual missing packet, including a second wait for it.
    #[cfg(test)]
    pub(super) last_gap: u64,
}

fn relay_gain(packet: &Audio) -> f32 {
    match packet.volume_adjustment {
        v if v.is_finite() && v > 0. => v.min(3.),
        _ => 1.,
    }
}

// CELT-only packets have no in-band FEC for the preceding frame (RFC 6716 §3.1).
fn celt_tick(packet: &Audio) -> bool {
    packet.opus_data.first().is_some_and(|toc| toc & 0x80 != 0)
        && opus::packet::get_nb_samples(&packet.opus_data, RATE).ok() == Some(TICK)
}

struct Speaker {
    codec: Decoder,
    queue: BTreeMap<u64, Audio>,
    expected: Option<u64>,
    prebuffer: u8,
    spare: u8,
    fast: bool,
    lost: u8,
    added_delay: u8,
    excess_samples: usize,
    draining: bool,
    stable_ticks: u8,
    consecutive: u8,
    reordered: Option<u64>,
    gain: f32,
    local: Option<f32>,
    // Preserve Opus's 120 ms maximum without moving 23 KiB per speaker
    // on map growth or retaining every idle speaker's PCM allocation.
    block: Box<[f32]>,
    at: usize,
    end: usize,
    terminating: bool,
}
impl Speaker {
    fn new() -> Result<Self> {
        Ok(Self {
            codec: Decoder::new(RATE, Channels::Mono)?,
            queue: BTreeMap::new(),
            expected: None,
            prebuffer: PREBUFFER,
            spare: 0,
            fast: false,
            lost: 0,
            added_delay: 0,
            excess_samples: 0,
            draining: false,
            stable_ticks: 0,
            consecutive: 0,
            reordered: None,
            gain: 1.,
            local: None,
            block: vec![0.; TICK * 12].into_boxed_slice(),
            at: 0,
            end: 0,
            terminating: false,
        })
    }

    fn reset_timing(&mut self) {
        self.expected = None;
        self.lost = 0;
        self.added_delay = 0;
        self.excess_samples = 0;
        self.draining = false;
        self.stable_ticks = 0;
        self.consecutive = 0;
        self.reordered = None;
        self.terminating = false;
        self.fast = false;
        self.spare = 0;
        let _ = self.codec.reset_state();
    }

    fn insert(&mut self, packet: Audio) {
        let n = packet.frame_number;
        if let Some(expected) = self.expected {
            if n < expected {
                // Rejoin only at a tick just concealed by PLC. Never replay
                // a previously decoded frame or replace in-band recovery.
                let behind = expected - n;
                if behind > u64::from(self.lost.min(3)) {
                    return;
                }
                if self.queue.is_empty()
                    || (behind == 1
                        && !packet.is_terminator
                        && celt_tick(&packet)
                        && self.queued_celt_after(n))
                {
                    self.lost -= behind as u8;
                    self.expected = Some(n);
                    self.add_delay(behind as usize);
                    self.queue.insert(n, packet);
                }
                return;
            }
            if n - expected > MAX_DELAY {
                self.queue.clear();
                self.at = 0;
                self.end = 0;
                self.prebuffer = PREBUFFER;
                self.reset_timing();
            }
        }
        if n.checked_add(1)
            .is_some_and(|id| self.queue.contains_key(&id))
        {
            self.reordered = Some(n);
        }
        self.queue.entry(n).or_insert(packet);
        while self.queue.len() > MAX_DELAY as usize {
            self.queue.pop_first();
        }
    }
    // Two successors can be queued before a late tick reaches the mixer.
    // Accept only consecutive, unplayed audio from the same talkspurt.
    fn queued_celt_after(&self, frame: u64) -> bool {
        (1..=2).contains(&self.queue.len())
            && self.queue.iter().enumerate().all(|(i, (&n, p))| {
                n.checked_sub(frame) == Some(i as u64 + 1)
                    && (i + 1 == self.queue.len() || !p.is_terminator)
                    && celt_tick(p)
            })
    }
    fn add_delay(&mut self, ticks: usize) {
        self.draining = false;
        self.excess_samples = (self.excess_samples + ticks * TICK).min(MAX_DELAY as usize * TICK);
        self.stable_ticks = 0;
    }
    fn decode(&mut self, stats: &mut Totals, on_decode: &mut impl FnMut(u64)) -> bool {
        let Some(next) = self
            .expected
            .or_else(|| self.queue.first_key_value().map(|(&n, _)| n))
        else {
            return false;
        };
        while self.queue.first_key_value().is_some_and(|(&n, _)| n < next) {
            self.queue.pop_first();
        }
        let mut wait_for_late = false;
        let mut concealed = false;
        let len = if let Some(packet) = self.queue.remove(&next) {
            self.terminating = packet.is_terminator;
            if packet.opus_data.is_empty() {
                // An empty PTT end consumes one wire sequence number but
                // carries no PCM. Keep the next turn's fast-start hint in sync.
                self.expected = next.checked_add(1);
                if self.queue.is_empty() {
                    return false;
                }
                self.block[..TICK].fill(0.);
                self.at = 0;
                self.end = TICK;
                return true;
            }
            self.lost = 0;
            self.consecutive = self.consecutive.saturating_add(1);
            if self.consecutive >= CLEAN_TICKS {
                self.added_delay = 0;
            }
            self.gain = relay_gain(&packet);
            let result = self
                .codec
                .decode_float(&packet.opus_data, &mut self.block, false);
            if result.is_ok() {
                on_decode(next);
            }
            result
        } else {
            concealed = true;
            // Opus PLC covers short holes. Do not synthesize speech indefinitely.
            if self.lost >= 6 {
                return false;
            }
            self.consecutive = 0;
            // A device can release two 10 ms frames together. When they
            // recently arrived reversed, keep the first eligible for playout.
            // With two successors, never add a wait for a hypothetical packet.
            let paired = self
                .reordered
                .is_some_and(|n| next.abs_diff(n) < u64::from(CLEAN_TICKS))
                && self.queue.len() == 1
                && self.queued_celt_after(next);
            if (self.queue.is_empty() || paired) && self.lost == 0 && self.added_delay < 2 {
                // Allow two early waits before advancing the PLC cursor.
                // Let a late packet arrive without discarding its first syllable.
                self.added_delay += 1;
                self.add_delay(1);
                wait_for_late = true;
            } else {
                self.lost += 1;
            }
            // A following Opus packet can contain redundancy for a missing
            // packet. The decoder performs PLC when no redundancy is available.
            if !wait_for_late
                && let Some((n, packet)) = self.queue.first_key_value()
                && (1..=4).contains(&(n - next))
                && !packet.opus_data.is_empty()
                && opus::packet::get_nb_samples(&packet.opus_data, RATE).ok()
                    == Some((n - next) as usize * TICK)
            {
                self.codec.decode_float(
                    &packet.opus_data,
                    &mut self.block[..(n - next) as usize * TICK],
                    true,
                )
            } else {
                self.codec.decode_float(&[], &mut self.block[..TICK], false)
            }
        };
        let Ok(len) = len else { return false };
        if len == 0 || len % TICK != 0 {
            return false;
        }
        if concealed || len != TICK {
            self.fast = false;
            self.spare = 0;
        } else if !self.terminating && !self.fast {
            self.spare = if self
                .queue
                .first_key_value()
                .is_some_and(|(&n, _)| n > next && n - next == 1)
            {
                self.spare.saturating_add(1)
            } else {
                0
            };
        }
        if concealed {
            stats.concealed += (len / TICK) as u64;
            #[cfg(test)]
            {
                stats.last_gap = next;
            }
        } else {
            stats.received += (len / TICK) as u64;
        }
        self.expected = if wait_for_late {
            Some(next)
        } else {
            next.checked_add((len / TICK) as u64)
        };
        self.at = 0;
        self.end = len;
        self.expected.is_some()
    }
    /// Only compress buffered, consecutive 10 ms packets with matching
    /// relay gain. Never wait for a packet, bridge a gap or cross a PTT end.
    fn recover(
        &mut self,
        recovery: &mut Option<&mut CatchUp>,
        stats: &mut Totals,
        mut observe: impl FnMut(u64, usize),
    ) {
        if self.terminating || self.lost != 0 || self.end != TICK || self.queue.is_empty() {
            self.stable_ticks = 0;
            return;
        }
        // A 20 ms callback can alternate between one and two spare ticks.
        // Do not chase these fluctuations. A large queue after concealment
        // indicates a path change, so drain until that extra time is repaid.
        self.draining |= self.queue.len() >= 4 && self.excess_samples >= TICK;
        if self.queue.len() < 2 && !self.draining {
            self.stable_ticks = 0;
            return;
        }
        self.stable_ticks = self.stable_ticks.saturating_add(1);
        // After a burst, use the earlier window only with 50 ms of verified
        // speech ahead. Two ticks join this block. Three stay in reserve.
        // A reversed packet keeps this talkspurt on the conservative path.
        let early = self.stable_ticks == ADJUST_INTERVAL
            && self.excess_samples >= 4 * TICK
            && self.reordered.is_none();
        let needed = if early { 5 } else { 2 };
        if (!early && self.stable_ticks < STABLE_TICKS)
            || self.queue.len() < needed as usize
            || recovery.is_none()
            || (!self.draining && self.consecutive < 2 * CLEAN_TICKS && self.queue.len() < 6)
        {
            return;
        }
        let Some(first) = self.expected.filter(|n| *n <= u64::MAX - needed) else {
            return;
        };
        for n in first..first + needed {
            if !self.queue.get(&n).is_some_and(|packet| {
                !packet.is_terminator
                    && relay_gain(packet) == self.gain
                    && opus::packet::get_nb_samples(&packet.opus_data, RATE).ok() == Some(TICK)
            }) {
                return;
            }
        }
        let Some(algorithm) = recovery.take() else {
            return;
        };
        self.stable_ticks = STABLE_TICKS - ADJUST_INTERVAL;
        for n in first..first + 2 {
            let Some(packet) = self.queue.remove(&n) else {
                return;
            };
            if self
                .codec
                .decode_float(
                    &packet.opus_data,
                    &mut self.block[self.end..self.end + TICK],
                    false,
                )
                .ok()
                != Some(TICK)
            {
                return;
            }
            stats.received += 1;
            observe(n, self.end);
            self.end += TICK;
            self.expected = Some(n + 1);
        }
        let removed = algorithm.shorten(&mut self.block[..self.end]);
        stats.shortened += removed as u64;
        self.end -= removed;
        self.excess_samples = self.excess_samples.saturating_sub(removed);
        self.draining &= self.excess_samples >= TICK / 2;
    }
    #[cfg(all(test, feature = "audio"))]
    fn mix(&mut self, into: &mut [f32; TICK], level: u16) -> bool {
        self.mix_into(
            into,
            level,
            &mut |_, _| {},
            &mut None,
            &mut Totals::default(),
        )
    }
    fn mix_into(
        &mut self,
        into: &mut [f32; TICK],
        level: u16,
        on_decode: &mut impl FnMut(u64, usize),
        recovery: &mut Option<&mut CatchUp>,
        stats: &mut Totals,
    ) -> bool {
        if self.prebuffer > 0 {
            self.prebuffer -= 1;
            return true;
        }
        // Personal compensation is applied after native volume adjustment.
        // Ramp non-zero changes across one tick. Local mute is immediate.
        let target = f32::from(level.min(200)) / 100.;
        let mut local = if level == 0 {
            0.
        } else {
            self.local.unwrap_or(target)
        };
        let step = (target - local) / TICK as f32;
        self.local = Some(target);
        let mut written = 0;
        while written < TICK {
            if self.at == self.end {
                if !self.decode(stats, &mut |n| on_decode(n, written)) {
                    return false;
                }
                self.recover(recovery, stats, |n, offset| on_decode(n, written + offset));
            }
            let n = (TICK - written).min(self.end - self.at);
            for (dst, &sample) in into[written..written + n]
                .iter_mut()
                .zip(&self.block[self.at..self.at + n])
            {
                local += step;
                *dst += sample * self.gain * local;
            }
            self.at += n;
            written += n;
            if self.at == self.end && self.terminating {
                if self.queue.is_empty() {
                    return false;
                }
                self.reset_timing();
            }
        }
        true
    }
}

struct Recent {
    next: u64,
    ended: Instant,
    spare: u8,
}

pub struct Mixer {
    chime_frame: usize,
    last_join: Option<Instant>,
    speakers: HashMap<u32, Speaker>,
    levels: BTreeMap<u32, u16>,
    limiter: SoftClip,
    recovery: CatchUp,
    // No PCM or decoder retained while silent. Never transfer timing across
    // rooms, devices, sequence gaps, different senders or long pauses.
    recent: lru::LruCache<u32, Recent>,
    totals: Totals,
}
impl Default for Mixer {
    fn default() -> Self {
        Self {
            chime_frame: 0,
            last_join: None,
            speakers: HashMap::new(),
            levels: BTreeMap::new(),
            limiter: SoftClip::new(Channels::Mono),
            recovery: CatchUp::default(),
            recent: lru::LruCache::new(NonZeroUsize::new(MAX_SPEAKERS).unwrap()),
            totals: Totals::default(),
        }
    }
}
impl Mixer {
    /// A short, quiet rising dyad. Synthesized after voice decode, before
    /// limiting, and never queued for the microphone encoder.
    pub fn joined(&mut self) {
        if self
            .last_join
            .is_none_or(|at| at.elapsed() >= Duration::from_millis(700))
        {
            self.chime_frame = 16;
            self.last_join = Some(Instant::now());
        }
    }

    fn chime(&mut self, mono: &mut [f32; TICK]) {
        if self.chime_frame == 0 {
            return;
        }
        let start = (16 - self.chime_frame) * TICK;
        for (i, sample) in mono.iter_mut().enumerate() {
            let t = (start + i) as f32 / RATE as f32;
            let note = |t: f32, hz: f32| {
                if !(0.0..0.1).contains(&t) {
                    return 0.;
                }
                let shape = (t * 160.).min(1.) * (1. - t * 10.).powi(2);
                (std::f32::consts::TAU * hz * t).sin() * shape
            };
            *sample += 0.07 * (note(t, 740.) + note(t - 0.06, 988.));
        }
        self.chime_frame -= 1;
    }

    pub fn totals(&self) -> Totals {
        self.totals
    }
    pub fn set_levels(&mut self, levels: BTreeMap<u32, u16>) {
        self.levels = levels;
    }
    pub fn push(&mut self, packet: Audio) {
        if packet.sender_session == 0
            || packet.opus_data.len() > 1024
            || (packet.opus_data.is_empty() && !packet.is_terminator)
        {
            return;
        }
        if !packet.opus_data.is_empty()
            && !matches!(opus::packet::get_nb_samples(&packet.opus_data,RATE),Ok(n) if n>0 && n<=TICK*12 && n%TICK==0)
        {
            return;
        }
        let session = packet.sender_session;
        if let Some(speaker) = self.speakers.get_mut(&session) {
            speaker.insert(packet);
        } else if !packet.opus_data.is_empty()
            // A late copy of a finished turn must not allocate a fresh
            // decoder. Allow legacy clients to reset clocks after silence.
            && !self.recent.peek(&session).is_some_and(|last| {
                packet.frame_number < last.next && last.ended.elapsed() < Duration::from_millis(200)
            })
            && self.speakers.len() < MAX_SPEAKERS
            && let Ok(mut speaker) = Speaker::new()
        {
            if let Some(previous) = self.recent.pop(&session)
                && previous.next == packet.frame_number
                && previous.ended.elapsed() < RECENT
                && opus::packet::get_nb_samples(&packet.opus_data, RATE).ok() == Some(TICK)
            {
                speaker.expected = Some(previous.next);
                speaker.spare = previous.spare;
                if previous.spare >= SPARE_TICKS {
                    speaker.prebuffer -= 1;
                    speaker.fast = true;
                }
            }
            speaker.insert(packet);
            self.speakers.insert(session, speaker);
        }
    }
    /// No other speaker may be delayed. A just-late 10 ms packet may
    /// still arrive before the next hardware deadline.
    pub fn pending_packet(&self) -> bool {
        self.speakers.len() == 1 && self.waiting_for_audio()
    }
    // A watch can pull several ticks at once. All speakers share that
    // hardware deadline, even if just one has a packet in flight.
    pub(super) fn waiting_for_audio(&self) -> bool {
        self.speakers.values().any(|s| {
            s.prebuffer == 0
                && s.lost == 0
                && s.end - s.at < TICK
                && !s.terminating
                && s.expected.is_some_and(|n| !s.queue.contains_key(&n))
        })
    }
    pub fn silent(&self) -> bool {
        self.speakers.is_empty() && self.chime_frame == 0
    }
    // A device stall can leave both encoded packets and partly decoded
    // multi-tick PCM. Count only packets that never reached the decoder.
    pub(super) fn discard_backlog(&mut self) -> usize {
        let queued = self.speakers.values().map(|s| s.queue.len()).sum();
        self.clear();
        queued
    }
    pub fn clear(&mut self) {
        self.chime_frame = 0;
        self.speakers.clear();
        self.recent.clear();
        self.limiter = SoftClip::new(Channels::Mono);
    }
    pub fn mix(&mut self) -> [f32; TICK] {
        self.mix_observed(|_, _, _| {})
    }
    /// Observe each received Opus frame by session, sequence and sample offset.
    /// For a compressed window the offset is a conservative upper bound.
    /// PLC and FEC are never counted as received originals.
    pub fn mix_observed(&mut self, mut on_decode: impl FnMut(u32, u64, usize)) -> [f32; TICK] {
        let mut mono = [0.; TICK];
        let mut recovery = Some(&mut self.recovery);
        self.speakers.retain(|session, speaker| {
            let live = speaker.mix_into(
                &mut mono,
                self.levels.get(session).copied().unwrap_or(100),
                &mut |n, offset| on_decode(*session, n, offset),
                &mut recovery,
                &mut self.totals,
            );
            if !live
                && speaker.terminating
                && let Some(next) = speaker.expected
            {
                self.recent.put(
                    *session,
                    Recent {
                        next,
                        ended: Instant::now(),
                        spare: speaker.spare,
                    },
                );
            }
            live
        });
        self.chime(&mut mono);
        for sample in &mut mono {
            if !sample.is_finite() {
                *sample = 0.
            }
        }
        // libopus preserves in-range speech and rounds overloaded peaks without
        // a lookahead buffer. Retain the curve across consecutive blocks only.
        self.limiter.apply(&mut mono);
        if self.silent() {
            self.limiter = SoftClip::new(Channels::Mono);
        }
        mono
    }
}

#[cfg(all(test, feature = "audio"))]
mod tests {
    use super::*;

    #[test]
    fn chime_is_local_finite_and_cancelled_by_room_changes() {
        let mut mixer = Mixer::default();
        mixer.joined();
        for _ in 0..16 {
            let block = mixer.mix();
            assert!(block.iter().all(|v| v.is_finite() && v.abs() < 0.10));
            assert!(block.iter().any(|v| v.abs() > 0.00001));
        }
        assert!(mixer.silent());
        assert_eq!(mixer.totals().received, 0);
        mixer.joined();
        assert!(mixer.silent());
        let mut mixer = Mixer::default();
        mixer.joined();
        mixer.clear();
        assert!(mixer.silent());
    }

    #[test]
    fn speech_level_ignores_silence_and_resets_on_mute() {
        let mut mic = Microphone::new().unwrap();
        mic.encode(&mut [0.; TICK], true).unwrap();
        assert_eq!(mic.speech_db(), 0);
        for amplitude in [0.0283, 0.1414, 0.707] {
            for _ in 0..80 {
                let mut pcm = std::array::from_fn(|i| {
                    amplitude * (std::f32::consts::TAU * 600. * i as f32 / RATE as f32).sin()
                });
                mic.encode(&mut pcm, false).unwrap();
            }
            let db = mic.speech_db();
            assert!(
                db.abs_diff(if amplitude < 0.1 {
                    34
                } else if amplitude < 0.5 {
                    20
                } else {
                    6
                }) <= 1
            );
            mic.stop();
            assert_eq!(mic.speech_db(), 0);
        }
    }

    fn tone() -> [f32; FRAME] {
        std::array::from_fn(|i| {
            (i as f32 * std::f32::consts::TAU * 400. / RATE as f32).sin() * 0.42
        })
    }
    fn voice() -> Audio {
        let mut mic = Microphone::new().unwrap();
        Audio {
            sender_session: 1,
            opus_data: mic.encode(&mut tone(), false).unwrap().unwrap(),
            ..Audio::default()
        }
    }
    #[test]
    fn bandwidth_limits_control_packet_duration_and_payload() {
        for (bps, ticks) in [(558000, 1), (96000, 1), (56000, 1), (48000, 2), (24000, 4)] {
            let mut mic = Microphone::with_bandwidth(bps).unwrap();
            assert_eq!(mic.packet_ticks(), ticks);
            let mut count = 0;
            for _ in 0..100 {
                if let Some(encoded) = mic.encode(&mut tone(), true).unwrap() {
                    count += 1;
                    assert!((encoded.len() + 32) * 800 <= bps as usize * ticks as usize);
                    assert_eq!(
                        opus::packet::get_nb_samples(&encoded, RATE).unwrap(),
                        ticks as usize * TICK
                    );
                }
            }
            assert_eq!(count, 100 / ticks);
        }
        let mut mic = Microphone::new().unwrap();
        assert_eq!(mic.lookahead().unwrap(), 120);
    }
    #[test]
    fn jitter_growth_and_termination_are_bounded() {
        let mut speaker = Speaker::new().unwrap();
        let packet = voice();
        speaker.insert(packet.clone());
        let mut out = [0.; TICK];
        for _ in 0..=PREBUFFER {
            assert!(speaker.mix(&mut out, 100));
        }
        for n in 1..=3 {
            assert!(speaker.mix(&mut out, 100));
            assert_eq!(speaker.added_delay, n.min(2) as u8);
            if n < 3 {
                assert_eq!(speaker.expected, Some(n));
            }
            let frame_number = speaker.expected.unwrap();
            speaker.insert(Audio {
                frame_number,
                ..packet.clone()
            });
            assert!(speaker.mix(&mut out, 100));
        }
        let n = speaker.expected.unwrap();
        speaker.insert(Audio {
            frame_number: n,
            is_terminator: true,
            opus_data: vec![],
            ..packet.clone()
        });
        speaker.insert(Audio {
            frame_number: n + 1,
            is_terminator: true,
            ..packet
        });
        assert!(speaker.mix(&mut out, 100));
        assert_eq!(speaker.added_delay, 0);
        assert!(!speaker.mix(&mut out, 100));
    }

    #[test]
    fn a_reversed_celt_pair_can_rejoin_only_an_unplayed_hole() {
        let mut speaker = Speaker::new().unwrap();
        let data = voice();
        assert_ne!(data.opus_data[0] & 0x80, 0);
        let frame = |frame_number| Audio {
            frame_number,
            ..data.clone()
        };
        let mut stats = Totals::default();
        let mut played = Vec::new();
        speaker.insert(frame(0));
        assert!(speaker.decode(&mut stats, &mut |n| played.push(n)));
        speaker.insert(frame(2));
        assert!(speaker.decode(&mut stats, &mut |n| played.push(n)));
        assert_eq!(speaker.expected, Some(2));
        assert_eq!(speaker.lost, 1);
        speaker.insert(frame(1));
        assert_eq!(speaker.expected, Some(1));
        assert_eq!(speaker.lost, 0);
        speaker.insert(frame(0));
        speaker.insert(frame(1));
        for _ in 0..2 {
            assert!(speaker.decode(&mut stats, &mut |n| played.push(n)));
        }
        speaker.insert(frame(2));
        assert!(speaker.queue.is_empty());
        assert_eq!(played, [0, 1, 2]);
        assert_eq!((stats.received, stats.concealed), (3, 1));
    }

    #[test]
    fn two_unplayed_celt_ticks_accept_the_preceding_original_without_extra_wait() {
        let data = voice();
        let frame = |frame_number| Audio {
            frame_number,
            ..data.clone()
        };
        let mut speaker = Speaker::new().unwrap();
        let mut stats = Totals::default();
        let mut played = Vec::new();
        speaker.insert(frame(0));
        assert!(speaker.decode(&mut stats, &mut |n| played.push(n)));
        // A reordered pair was seen recently. Two queued ticks must not
        // trigger additional speculative buffering if frame 1 never arrives.
        speaker.reordered = Some(0);
        speaker.insert(frame(2));
        speaker.insert(frame(3));
        assert!(speaker.decode(&mut stats, &mut |n| played.push(n)));
        assert_eq!(
            (speaker.expected, speaker.lost, speaker.added_delay),
            (Some(2), 1, 0)
        );
        speaker.insert(frame(1));
        speaker.insert(frame(1));
        for _ in 0..3 {
            assert!(speaker.decode(&mut stats, &mut |n| played.push(n)));
        }
        speaker.insert(frame(1));
        assert!(speaker.queue.is_empty());
        assert_eq!(played, [0, 1, 2, 3]);
        assert_eq!((stats.received, stats.concealed), (4, 1));
    }

    #[test]
    fn late_rejoin_cannot_cross_an_end_marker_gap_or_codec_boundary() {
        let data = voice();
        let frame = |frame_number| Audio {
            frame_number,
            ..data.clone()
        };
        let mut mic = Microphone::with_bandwidth(48_000).unwrap();
        assert!(mic.encode(&mut tone(), true).unwrap().is_none());
        let long = mic.encode(&mut tone(), true).unwrap().unwrap();
        let reject = |late: Audio, following: Vec<Audio>| {
            let mut speaker = Speaker::new().unwrap();
            speaker.expected = Some(2);
            speaker.lost = 1;
            for packet in following {
                speaker.insert(packet);
            }
            speaker.insert(late);
            assert_eq!(speaker.expected, Some(2));
            assert!(!speaker.queue.contains_key(&1));
        };
        let end = |n| Audio {
            is_terminator: true,
            ..frame(n)
        };
        let long = |n| Audio {
            opus_data: long.clone(),
            ..frame(n)
        };
        reject(frame(1), vec![frame(2), frame(4)]);
        reject(frame(1), vec![frame(2), frame(3), frame(4)]);
        reject(end(1), vec![frame(2), frame(3)]);
        reject(frame(1), vec![end(2), frame(3)]);
        reject(long(1), vec![frame(2), frame(3)]);
        reject(frame(1), vec![frame(2), long(3)]);
    }

    #[test]
    fn a_stall_discards_partially_played_audio_and_unsent_microphone_samples() {
        for bps in [48_000, 24_000] {
            let mut mic = Microphone::with_bandwidth(bps).unwrap();
            let size = mic.packet_ticks();
            let mut mix = Mixer::default();
            for i in 0..3 * size - 1 {
                if let Some(opus_data) = mic.encode(&mut tone(), true).unwrap() {
                    mix.push(Audio {
                        sender_session: 1,
                        frame_number: i + 1 - size,
                        opus_data,
                        ..Default::default()
                    });
                }
            }
            for _ in 0..=PREBUFFER {
                mix.mix();
            }
            assert_eq!(mix.speakers[&1].at, TICK);
            assert_eq!(mix.speakers[&1].end, size as usize * TICK);
            assert_eq!(mix.discard_backlog(), 1);
            assert!(mix.silent());
            assert_eq!(mix.mix(), [0.; TICK]);
            assert_eq!(mix.totals().received, size);

            // Compare bit-for-bit with a fresh encoder after the gap. The
            // unfinished packet must never be joined to the new utterance.
            assert!(mic.stop());
            let mut clean = Microphone::with_bandwidth(bps).unwrap();
            for _ in 0..size {
                let signal = tone().map(|s| -s * 0.25);
                let mut a = signal;
                let mut b = signal;
                assert_eq!(
                    mic.encode(&mut a, true).unwrap(),
                    clean.encode(&mut b, true).unwrap()
                );
            }
        }
    }

    #[test]
    fn no_replay_of_a_late_packet_covered_by_multiframe_recovery() {
        for bandwidth in [48_000, 24_000] {
            let mut mic = Microphone::with_bandwidth(bandwidth).unwrap();
            let size = mic.packet_ticks();
            let mut packets = (0..size * 3)
                .filter_map(|_| mic.encode(&mut tone(), true).unwrap())
                .enumerate()
                .map(|(n, opus_data)| Audio {
                    sender_session: 3,
                    frame_number: n as u64 * size,
                    opus_data,
                    ..Default::default()
                });
            let mut mix = Mixer::default();
            mix.push(packets.next().unwrap());
            let late = packets.next().unwrap();
            mix.push(packets.next().unwrap());
            let mut played = Vec::new();
            for _ in 0..u64::from(PREBUFFER) + size + 1 {
                mix.mix_observed(|_, n, _| played.push(n));
            }
            assert_eq!(mix.totals().concealed, size);
            mix.push(late.clone());
            for _ in 1..size * 2 {
                mix.mix_observed(|_, n, _| played.push(n));
            }
            mix.push(late);
            assert!(mix.speakers[&3].queue.is_empty());
            assert_eq!(played, [0, size * 2]);
            assert_eq!(mix.totals().received, 2 * size);
            assert_eq!(mix.totals().concealed, size);
        }
    }

    #[test]
    fn a_separate_ptt_end_marker_advances_the_wire_clock_once() {
        let packet = voice();
        let mut mix = Mixer::default();
        // Accept a peer's empty end marker as well as our normal 10 ms
        // encoded silence. Both consume one sequence number.
        for frame_number in 0..=130 {
            let mut p = Audio {
                frame_number,
                ..packet.clone()
            };
            if frame_number == 130 {
                p.is_terminator = true;
                p.opus_data.clear();
            }
            mix.push(p);
            mix.mix();
        }
        for _ in 0..PREBUFFER {
            mix.mix();
        }
        assert!(mix.silent());
        assert_eq!(mix.totals().received, 130);
        assert_eq!(mix.totals().concealed, 0);
        mix.push(Audio {
            frame_number: 131,
            ..packet
        });
        assert_eq!(mix.speakers[&1].prebuffer, PREBUFFER - 1);
        assert_eq!(mix.speakers[&1].lost, 0);
        assert_eq!(mix.speakers[&1].added_delay, 0);
    }

    #[test]
    fn speech_gate_and_no_encoded_tail_on_mute() {
        let mut mic = Microphone::new().unwrap();
        assert!(mic.encode(&mut [0.; FRAME], false).unwrap().is_none());
        assert!(mic.encode(&mut tone(), false).unwrap().is_some());
        assert!(mic.stop());
        assert!(!mic.stop());
        assert!(!mic.active());
        assert!(mic.encode(&mut [0.; FRAME], false).unwrap().is_none());
        assert!(mic.encode(&mut [0.; FRAME], true).unwrap().is_some());
        let mut ends = 0;
        for _ in 0..25 {
            if let Some(v) = mic.encode(&mut [0.; FRAME], false).unwrap()
                && v.is_empty()
            {
                ends += 1;
            }
        }
        assert_eq!(ends, 1);
    }

    #[test]
    fn automatic_gate_keeps_dc_rejection_between_turns() {
        for bps in [0, 48_000, 24_000] {
            let mut mic = Microphone::with_bandwidth(bps).unwrap();
            let mut unexpected = 0;
            // A steady offset may produce a single opening transient.
            // It must decay once and remain quiet indefinitely.
            for tick in 0..250 {
                let packet = mic.encode(&mut [0.038; FRAME], false).unwrap();
                if tick > 30 && packet.is_some() {
                    unexpected += 1;
                }
            }
            assert_eq!(unexpected, 0, "reopened on constant input");
            assert!(!mic.active());
            for _ in 0..mic.packet_ticks() {
                let mut speech = tone().map(|s| s * 0.04 + 0.038);
                mic.encode(&mut speech, false).unwrap();
            }
            assert!(mic.active(), "quiet voice did not open the first packet");
            let mut ends = 0;
            for _ in 0..150 {
                if let Some(packet) = mic.encode(&mut [0.038; FRAME], false).unwrap()
                    && packet.is_empty()
                {
                    ends += 1;
                }
            }
            assert_eq!(ends, 1);
            // Hard boundaries such as mute and channel changes still reset all
            // state. No DC tail or sub-packet speech can cross that boundary.
            mic.stop();
            assert!(mic.encode(&mut [0.; FRAME], false).unwrap().is_none());
            assert_eq!(mic.previous, 0.);
            assert_eq!(mic.filtered, 0.);
            assert!(mic.pending.iter().all(|&v| v == 0.));
        }
    }
    #[test]
    fn a_late_packet_cannot_delay_a_second_talker_or_extend_plc() {
        let mut mixer = Mixer::default();
        let packet = voice();
        mixer.push(packet.clone());
        for _ in 0..=PREBUFFER {
            assert!(!mixer.pending_packet());
            mixer.mix();
        }
        assert!(mixer.pending_packet());
        mixer.push(Audio {
            frame_number: 2,
            ..packet.clone()
        });
        assert!(mixer.pending_packet());
        mixer.push(Audio {
            frame_number: 1,
            ..packet.clone()
        });
        assert!(!mixer.pending_packet());
        mixer.mix();
        mixer.mix();
        assert!(mixer.pending_packet());
        mixer.push(Audio {
            sender_session: 2,
            ..packet
        });
        assert!(!mixer.pending_packet());
        for _ in 0..16 {
            mixer.mix();
        }
        assert!(mixer.silent());
        assert!(!mixer.pending_packet());
    }
    #[test]
    fn reorders_conceals_and_releases_speakers() {
        let mut mixer = Mixer::default();
        let packet = voice();
        for session in 1..=3 {
            for frame in [1, 0, 0, 2, 3, 7, 6] {
                mixer.push(Audio {
                    sender_session: session,
                    frame_number: frame,
                    is_terminator: frame == 7,
                    ..packet.clone()
                });
            }
        }
        assert_eq!(mixer.speakers.len(), 3);
        for _ in 0..PREBUFFER {
            assert_eq!(mixer.mix(), [0.; TICK]);
        }
        assert_eq!(mixer.totals.received, 0);
        assert_eq!(mixer.totals.concealed, 0);
        for n in 0..8 {
            let mixed = mixer.mix();
            if !(4..6).contains(&n) {
                assert!(mixed.iter().any(|v| v.abs() > 0.01));
            }
            assert!(mixed.iter().all(|v| v.is_finite() && v.abs() <= 1.));
        }
        assert!(mixer.silent());
        let meter = super::super::Meter::default();
        meter.record(mixer.totals);
        let snapshot = meter.snapshot();
        assert_eq!(snapshot.received_ms, 3 * 6 * 10);
        assert_eq!(snapshot.concealed_ms, 3 * 2 * 10);
        assert_eq!(snapshot.recovered_ms, 0);
    }
    #[test]
    fn early_recovery_requires_the_entire_reserve_to_be_usable() {
        let packet = voice();
        let mut paired = Microphone::with_bandwidth(48_000).unwrap();
        assert!(paired.encode(&mut tone(), true).unwrap().is_none());
        let long_packet = paired.encode(&mut tone(), true).unwrap().unwrap();
        let check = |edit: &dyn Fn(&mut Speaker), extra: usize| {
            let mut speaker = Speaker::new().unwrap();
            speaker.add_delay(4);
            speaker.stable_ticks = ADJUST_INTERVAL - 1;
            for frame_number in 0..=6 {
                speaker.insert(Audio {
                    frame_number,
                    ..packet.clone()
                });
            }
            let mut stats = Totals::default();
            assert!(speaker.decode(&mut stats, &mut |_| {}));
            // The first two frames qualify in every case. Vary only the end
            // of the reserve or the amount of time we have to repay.
            edit(&mut speaker);
            let mut algorithm = CatchUp::default();
            let mut recovery = Some(&mut algorithm);
            let queued = speaker.queue.len();
            speaker.recover(&mut recovery, &mut stats, |_, _| {});
            assert_eq!(recovery.is_none(), extra == 2);
            assert_eq!(speaker.queue.len(), queued - extra);
            assert_eq!(stats.received as usize, 1 + extra);
        };
        check(
            &|s| {
                s.queue.remove(&5);
            },
            0,
        );
        check(&|s| s.queue.get_mut(&5).unwrap().is_terminator = true, 0);
        check(&|s| s.queue.get_mut(&5).unwrap().volume_adjustment = 0.5, 0);
        check(
            &|s| s.queue.get_mut(&5).unwrap().opus_data = long_packet.clone(),
            0,
        );
        check(&|s| s.excess_samples -= 1, 0);
        check(&|_| {}, 2);
    }
    #[test]
    fn ordered_burst_recovery_keeps_a_reserve_and_preserves_the_source() {
        // Withhold six packets. The startup reserve absorbs two ticks,
        // leaving four PLC ticks before the burst reaches the decoder.
        let mut encoder = Microphone::new().unwrap();
        let frames: Vec<_> = (1..=100)
            .map(|n| Audio {
                sender_session: 1,
                frame_number: n,
                opus_data: encoder.encode(&mut tone(), true).unwrap().unwrap(),
                is_terminator: n == 100,
                ..Audio::default()
            })
            .collect();
        for reversed in [false, true] {
            let mut mixer = Mixer::default();
            let mut last = 0;
            let mut windows = Vec::new();
            for tick in 0..120 {
                if tick == 26 {
                    let mut burst = frames[20..26].to_vec();
                    if reversed {
                        burst.swap(3, 4);
                    }
                    for packet in burst {
                        mixer.push(packet);
                    }
                }
                if !(20..26).contains(&tick)
                    && let Some(packet) = frames.get(tick)
                {
                    mixer.push(packet.clone());
                }
                let previous_frame = last;
                let before = mixer.totals().shortened;
                mixer.mix_observed(|_, n, _| {
                    assert_eq!(n, last + 1);
                    last = n;
                });
                let removed = mixer.totals().shortened - before;
                assert!(removed <= TICK as u64);
                // A three-frame window gives NetEq a chance to find a safe
                // join. It can legitimately keep the entire waveform.
                if last - previous_frame == 3 {
                    if let Some(previous) = windows.last() {
                        assert!(tick - previous >= usize::from(ADJUST_INTERVAL));
                    }
                    if windows.is_empty() && !reversed {
                        assert!(mixer.speakers[&1].queue.len() >= 3);
                    }
                    windows.push(tick);
                } else {
                    assert_eq!(removed, 0);
                }
            }
            assert!(mixer.silent());
            assert_eq!(
                (last, mixer.totals().received, mixer.totals().concealed),
                (100, 100, 4)
            );
            let wait = if reversed {
                STABLE_TICKS
            } else {
                ADJUST_INTERVAL
            };
            assert_eq!(windows.first(), Some(&(25 + usize::from(wait))));
        }
    }
    #[test]
    fn recovered_time_counts_actual_removed_samples_once_across_channel_changes() {
        let mut mixer = Mixer::default();
        let mut mic = Microphone::new().unwrap();
        let meter = super::super::Meter::default();
        let mut decoded = 0usize;
        let mut played = 0usize;
        for frame_number in 0..180 {
            let mut samples = std::array::from_fn(|i| {
                (i as f32 * std::f32::consts::TAU * 200. / RATE as f32).sin() * 0.42
            });
            mixer.push(Audio {
                frame_number,
                sender_session: 1,
                opus_data: mic.encode(&mut samples, true).unwrap().unwrap(),
                ..Default::default()
            });
            // Keep the receive queue ahead of playout long enough to trigger
            // acceleration without introducing gaps, PLC or terminating frames.
            if frame_number >= 9 {
                mixer.mix_observed(|_, _, _| decoded += TICK);
                if decoded > 0 {
                    played += TICK;
                }
            }
        }
        let speaker = &mixer.speakers[&1];
        let removed = decoded - played - (speaker.end - speaker.at);
        assert!(removed > TICK);
        assert_eq!(mixer.totals.shortened, removed as u64);
        meter.record(mixer.totals);
        mixer.clear();
        meter.record(mixer.totals);
        let snapshot = meter.snapshot();
        assert_eq!(snapshot.recovered_ms, removed as u64 / 48);
        assert_eq!(snapshot.received_ms, decoded as u64 / 48);
        assert_eq!(snapshot.concealed_ms, 0);
    }
    #[test]
    fn a_recent_spare_tick_helps_only_the_same_healthy_sender() {
        let packet = voice();
        let play = |mix: &mut Mixer, start: u64, count: u64, gap: Option<u64>| {
            let mut first = None;
            let mut decoded = 0;
            for n in 0..count + 8 {
                if n < count && gap != Some(n) {
                    mix.push(Audio {
                        frame_number: start + n,
                        is_terminator: n + 1 == count,
                        ..packet.clone()
                    });
                }
                mix.mix_observed(|_, _, _| {
                    first.get_or_insert(n);
                    decoded += 1;
                });
            }
            assert!(mix.silent());
            assert_eq!(decoded, count - u64::from(gap.is_some()));
            first.unwrap()
        };
        let mut mix = Mixer::default();
        assert_eq!(play(&mut mix, 0, 130, None), 2);
        assert_eq!(play(&mut mix, 130, 25, None), 1);
        assert_eq!(play(&mut mix, 155, 50, Some(18)), 1);
        assert_eq!(play(&mut mix, 205, 130, None), 2);
        assert_eq!(play(&mut mix, 405, 130, None), 2);
        mix.clear();
        assert_eq!(play(&mut mix, 535, 130, None), 2);
        assert!(!mix.recent.contains(&2));
        mix.recent.get_mut(&1).unwrap().ended -= RECENT;
        assert_eq!(play(&mut mix, 665, 130, None), 2);
        assert_eq!(mix.totals.concealed, 1);
    }
    #[test]
    fn consecutive_short_turns_learn_timing_but_never_replay_a_finished_turn() {
        let mut mix = Mixer::default();
        let packet = voice();
        for turn in 0..6 {
            let mut first = None;
            for i in 0..36 {
                if i < 30 {
                    mix.push(Audio {
                        frame_number: turn * 30 + i,
                        is_terminator: i == 29,
                        ..packet.clone()
                    });
                }
                mix.mix_observed(|_, _, _| {
                    first.get_or_insert(i);
                });
            }
            assert_eq!(first, Some(if turn < 4 { 2 } else { 1 }));
            assert!(mix.silent());
            mix.push(Audio {
                frame_number: turn * 30 + 29,
                is_terminator: true,
                ..packet.clone()
            });
            assert!(mix.silent());
        }
        assert_eq!(mix.totals().received, 180);
        assert_eq!(mix.totals().concealed, 0);
        // Legacy clients reset frame counters after a long pause.
        mix.recent.get_mut(&1).unwrap().ended -= Duration::from_secs(6);
        mix.push(packet);
        assert_eq!(mix.speakers[&1].prebuffer, PREBUFFER);
    }

    #[test]
    fn per_member_level_is_local_bounded_and_does_not_affect_another_speaker() {
        let packet = voice();
        fn play(packet: &Audio, levels: BTreeMap<u32, u16>) -> [f32; TICK] {
            let mut mix = Mixer::default();
            mix.set_levels(levels);
            for id in 1..=2 {
                mix.push(Audio {
                    sender_session: id,
                    ..packet.clone()
                });
            }
            for _ in 0..PREBUFFER {
                let _ = mix.mix();
            }
            mix.mix()
        }
        let base = play(&packet, BTreeMap::from([(1, 0)]));
        assert!(base.iter().any(|v| v.abs() > 0.01));
        assert_eq!(base, play(&packet, BTreeMap::from([(2, 0)])));
        assert_eq!(play(&packet, BTreeMap::from([(1, 0), (2, 0)])), [0.; TICK]);
        assert_eq!(
            play(&packet, BTreeMap::from([(1, 0), (2, 500)])),
            play(&packet, BTreeMap::new())
        );
    }
    #[test]
    fn overlapping_loud_voices_have_rounded_peaks_and_no_extra_tick() {
        let packet = voice();
        let mut mix = Mixer::default();
        for sender_session in 1..=4 {
            mix.push(Audio {
                sender_session,
                ..packet.clone()
            });
        }
        for _ in 0..PREBUFFER {
            assert_eq!(mix.mix(), [0.; TICK]);
        }
        let block = mix.mix();
        let peak = block.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
        assert!((0.97..=1.0).contains(&peak));
        assert!(block.iter().filter(|s| s.abs() >= 0.99999).count() < TICK / 8);
        mix.clear();
        let mut fresh = Mixer::default();
        mix.push(packet.clone());
        fresh.push(packet);
        for _ in 0..=PREBUFFER {
            assert_eq!(mix.mix(), fresh.mix());
        }
    }

    #[test]
    fn bounded_under_overload_or_bad_packets() {
        let mut mixer = Mixer::default();
        let frame = voice();
        for i in 1..=100 {
            for n in 0..64 {
                mixer.push(Audio {
                    sender_session: i,
                    frame_number: n,
                    ..frame.clone()
                });
            }
        }
        assert_eq!(mixer.speakers.len(), MAX_SPEAKERS);
        assert!(
            mixer
                .speakers
                .values()
                .all(|s| s.queue.len() <= MAX_DELAY as usize)
        );
        mixer.clear();
        mixer.push(Audio {
            frame_number: u64::MAX,
            ..frame
        });
        for _ in 0..10 {
            mixer.mix();
        }
        assert!(mixer.silent());
    }
}
