//! CPAL 0.18 opens Android output with AAudio's default media usage. That
//! does not follow AudioManager.setCommunicationDevice. Use Oboe only for
//! this endpoint, with the same renderer, age limit and echo reference.
use super::{Error, RATE, Renderer, Result};
use oboe::{
    AudioApi, AudioOutputCallback, AudioOutputStreamSafe, AudioStream, AudioStreamAsync,
    AudioStreamBuilder, AudioStreamSafe, ContentType, DataCallbackResult, Mono, Output,
    PerformanceMode, Usage,
};
use std::sync::atomic::Ordering;

pub(in crate::audio) type PlaybackStream = AudioStreamAsync<Output, Callback>;

pub(in crate::audio) struct Callback {
    renderer: Renderer,
    xruns: i32,
    until_check: usize,
    delay_us: u64,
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
        .set_mono()
        .set_f32()
        .set_callback(Callback {
            renderer,
            xruns: 0,
            until_check: 0,
            delay_us: 0,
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
