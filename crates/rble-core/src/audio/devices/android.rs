//! Both sides request the same low-latency mono AAudio clock. The foreground
//! service still chooses the communication route. No codec runs in a callback.
use super::{BurstReserve, Error, RATE, Recorder, Renderer, Result, TICK};
use oboe::{
    AudioApi, AudioInputCallback, AudioInputStreamSafe, AudioOutputCallback, AudioOutputStreamSafe,
    AudioStream, AudioStreamAsync, AudioStreamBuilder, AudioStreamSafe, ContentType,
    DataCallbackResult, Input, InputPreset, Mono, Output, PerformanceMode,
    SampleRateConversionQuality, Usage,
};
use std::sync::atomic::Ordering;

pub(in crate::audio) type PlaybackStream = AudioStreamAsync<Output, Callback>;
pub(in crate::audio) type CaptureStream = AudioStreamAsync<Input, Microphone>;

pub(in crate::audio) struct Microphone {
    recorder: Recorder,
    xruns: i32,
    until_check: usize,
}

impl AudioInputCallback for Microphone {
    type FrameType = (f32, Mono);

    fn on_audio_ready(
        &mut self,
        stream: &mut dyn AudioInputStreamSafe,
        samples: &[f32],
    ) -> DataCallbackResult {
        if self.until_check == 0 {
            if let Ok(total) = stream.get_xrun_count() {
                let extra = total.saturating_sub(self.xruns).max(0);
                if extra > 0 {
                    self.recorder
                        .notify
                        .meter
                        .driver_xruns
                        .fetch_add(extra as u64, Ordering::Relaxed);
                }
                self.xruns = total;
            }
            self.until_check = RATE as usize / 4;
        }
        self.until_check = self.until_check.saturating_sub(samples.len());
        // No device timestamp available here. Do not invent a latency.
        self.recorder.accept(samples, 0);
        DataCallbackResult::Continue
    }

    fn on_error_after_close(&mut self, _: &mut dyn AudioInputStreamSafe, _: oboe::Error) {
        self.recorder.notify.failed.store(true, Ordering::Release);
        self.recorder.notify.worker.unpark();
    }
}

pub(super) fn capture(recorder: Recorder) -> Result<CaptureStream> {
    let mut stream = AudioStreamBuilder::default()
        .set_input()
        .set_audio_api(AudioApi::AAudio)
        // Avoid a second automatic gain/noise gate on top of the Rust DSP.
        .set_input_preset(InputPreset::VoiceRecognition)
        .set_performance_mode(PerformanceMode::LowLatency)
        .set_sample_rate(RATE as i32)
        .set_sample_rate_conversion_quality(SampleRateConversionQuality::Medium)
        .set_format_conversion_allowed(true)
        .set_mono()
        .set_f32()
        .set_frames_per_callback(TICK as i32)
        .set_callback(Microphone {
            recorder,
            xruns: 0,
            until_check: 0,
        })
        .open_stream()
        .map_err(|_| Error::AudioDevice)?;
    stream.start().map_err(|_| Error::AudioDevice)?;
    Ok(stream)
}

pub(in crate::audio) struct Callback {
    renderer: Renderer,
    xruns: i32,
    until_check: usize,
    delay_us: u64,
    reserve: BurstReserve,
}

impl AudioOutputCallback for Callback {
    type FrameType = (f32, Mono);

    fn on_audio_ready(
        &mut self,
        stream: &mut dyn AudioOutputStreamSafe,
        samples: &mut [f32],
    ) -> DataCallbackResult {
        if self.until_check == 0 {
            // Estimate driver buffering from its negotiated capacity in use.
            // Avoid querying hardware timestamps on every real-time callback.
            let frames = stream.get_buffer_size_in_frames().max(0) as u64;
            self.delay_us = frames * 1_000_000 / u64::from(RATE);
            if let Ok(total) = stream.get_xrun_count() {
                let extra = total.saturating_sub(self.xruns).max(0);
                if extra > 0 {
                    self.renderer
                        .notify
                        .meter
                        .driver_xruns
                        .fetch_add(extra as u64, Ordering::Relaxed);
                }
                let burst = stream.get_frames_per_burst();
                if let Some(target) = self.reserve.adjust(frames as i32, burst, extra > 0)
                    && stream.set_buffer_size_in_frames(target).is_err()
                {
                    self.reserve = BurstReserve::default();
                }
                self.xruns = total;
            }
            self.until_check = RATE as usize / 4;
        }
        self.until_check = self.until_check.saturating_sub(samples.len());
        self.renderer.fill(samples, self.delay_us);
        DataCallbackResult::Continue
    }

    fn on_error_after_close(&mut self, _: &mut dyn AudioOutputStreamSafe, _: oboe::Error) {
        self.renderer.notify.failed.store(true, Ordering::Release);
        self.renderer.notify.worker.unpark();
    }
}

pub(super) fn playback(renderer: Renderer) -> Result<PlaybackStream> {
    let mut stream = AudioStreamBuilder::default()
        .set_output()
        .set_audio_api(AudioApi::AAudio)
        .set_usage(Usage::VoiceCommunication)
        .set_content_type(ContentType::Speech)
        .set_performance_mode(PerformanceMode::LowLatency)
        .set_sample_rate(RATE as i32)
        .set_sample_rate_conversion_quality(SampleRateConversionQuality::Medium)
        .set_format_conversion_allowed(true)
        .set_mono()
        .set_f32()
        .set_callback(Callback {
            renderer,
            xruns: 0,
            until_check: 0,
            delay_us: 0,
            reserve: BurstReserve::default(),
        })
        .open_stream()
        .map_err(|_| Error::AudioDevice)?;
    let burst = stream.get_frames_per_burst();
    if burst > 0 {
        let _ = stream.set_buffer_size_in_frames(burst * 2);
    }
    stream.start().map_err(|_| Error::AudioDevice)?;
    Ok(stream)
}
