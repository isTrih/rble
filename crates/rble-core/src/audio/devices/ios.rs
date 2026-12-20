//! One RemoteIO per live call. Opening two independent units during an HFP
//! handoff can leave one running against the previous route. Swift configures
//! AVAudioSession, this owner opens both negotiated buses or neither.
use super::{Error, Gate, Input, Meter, Output, Result, select};
use coreaudio::audio_unit::{
    AudioUnit, Element, IOType, SampleFormat, Scope, StreamFormat,
    audio_format::LinearPcmFlags,
    audio_session_get_property,
    render_callback::{Args, data::Interleaved},
};
use objc2_audio_toolbox::{
    kAudioOutputUnitProperty_EnableIO, kAudioSessionProperty_CurrentHardwareIOBufferDuration,
    kAudioSessionProperty_CurrentHardwareInputLatency,
    kAudioSessionProperty_CurrentHardwareOutputLatency,
};
use std::{sync::Arc, thread::Thread};

type Buffers = (Option<Input>, Option<Output>);
type Frames = Args<Interleaved<f32>>;

fn format(channels: u16, rate: u32) -> StreamFormat {
    StreamFormat {
        channels: u32::from(channels),
        sample_rate: f64::from(rate),
        sample_format: SampleFormat::F32,
        flags: LinearPcmFlags::IS_PACKED | LinearPcmFlags::IS_FLOAT,
    }
}

// Read the same driver estimates as CPAL once per open, never on the I/O thread.
fn delay_us(property: u32) -> u64 {
    let latency = audio_session_get_property::<f32>(property).unwrap_or_default();
    let duration =
        audio_session_get_property::<f32>(kAudioSessionProperty_CurrentHardwareIOBufferDuration)
            .unwrap_or_default();
    ((latency + duration) * 1_000_000.) as u64
}

pub(in crate::audio) fn open(
    mode: &str,
    gate: Arc<Gate>,
    worker: Thread,
    meter: Arc<Meter>,
) -> Result<(AudioUnit, Buffers)> {
    let capture = matches!(mode, "duplex" | "capture");
    let listen = matches!(mode, "duplex" | "listen");
    let error = |_| Error::AudioDevice;
    let mut unit = AudioUnit::new_uninitialized(IOType::RemoteIO).map_err(error)?;
    for (scope, element, on) in [
        (Scope::Input, Element::Input, capture),
        (Scope::Output, Element::Output, listen),
    ] {
        unit.set_property(
            kAudioOutputUnitProperty_EnableIO,
            scope,
            element,
            Some(&u32::from(on)),
        )
        .map_err(error)?;
    }
    let mut negotiated_rate = None;
    let mut bus = |is_input: bool, scope, element| -> Result<(usize, u32)> {
        let (_, spec) = select("", is_input)?;
        let rate = spec.sample_rate();
        if negotiated_rate
            .replace(rate)
            .is_some_and(|last| last != rate)
        {
            return Err(Error::AudioDevice);
        }
        unit.set_stream_format(format(spec.channels(), rate), scope, element)
            .map_err(error)?;
        Ok((usize::from(spec.channels()), rate))
    };
    let mic = capture
        .then(|| bus(true, Scope::Output, Element::Input))
        .transpose()?;
    let speaker = listen
        .then(|| bus(false, Scope::Input, Element::Output))
        .transpose()?;
    let mut buffers = Buffers::default();
    if let Some((channels, rate)) = mic {
        let (mut recorder, input) =
            Input::prepare(channels, rate, gate.clone(), worker.clone(), meter.clone())?;
        let delay = delay_us(kAudioSessionProperty_CurrentHardwareInputLatency);
        unit.set_input_callback(move |args: Frames| {
            recorder.accept(args.data.buffer, delay);
            Ok(())
        })
        .map_err(error)?;
        buffers.0 = Some(input);
    }
    if let Some((channels, rate)) = speaker {
        let (mut renderer, output) = Output::prepare(channels, rate, gate, worker, meter)?;
        let delay = delay_us(kAudioSessionProperty_CurrentHardwareOutputLatency);
        unit.set_render_callback(move |args: Frames| {
            renderer.fill(args.data.buffer, delay);
            Ok(())
        })
        .map_err(error)?;
        buffers.1 = Some(output);
    }
    unit.initialize().map_err(error)?;
    unit.start().map_err(error)?;
    Ok((unit, buffers))
}
