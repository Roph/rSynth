use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, FromSample, SampleFormat, SizedSample, StreamConfig, SupportedBufferSize};

use crate::config::SharedMixerState;
use crate::midi_engine::AudioThreadDsp;

fn find_asio_host_id() -> Option<cpal::HostId> {
    cpal::available_hosts()
        .into_iter()
        .find(|id| id.name().eq_ignore_ascii_case("asio"))
}

pub(crate) fn is_asio_available() -> bool {
    find_asio_host_id().is_some()
}

fn resolve_audio_host(use_asio: bool) -> Result<cpal::Host, String> {
    if use_asio {
        let host_id = find_asio_host_id().ok_or_else(|| {
            "ASIO support is not available in this build (enable cpal \"asio\" feature in Cargo.toml)."
                .to_string()
        })?;
        cpal::host_from_id(host_id)
            .map_err(|e| format!("Failed to initialize ASIO host: {}", e))
    } else {
        Ok(cpal::default_host())
    }
}

pub(crate) fn enumerate_audio_output_devices(use_asio: bool) -> Vec<String> {
    let mut names = Vec::new();
    let Ok(host) = resolve_audio_host(use_asio) else {
        return names;
    };
    if let Ok(devs) = host.output_devices() {
        for d in devs {
            if let Ok(name) = d.name() {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
    }
    names
}

fn build_f32_output_stream(
    device: &cpal::Device,
    stream_config: &StreamConfig,
    channels_out: usize,
    dsp: &Arc<Mutex<AudioThreadDsp>>,
    shared: &Arc<SharedMixerState>,
) -> Result<cpal::Stream, cpal::BuildStreamError> {
    let dsp_cb = Arc::clone(dsp);
    let shared_cb = Arc::clone(shared);
    device.build_output_stream(
        stream_config,
        move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
            if let Ok(mut guard) = dsp_cb.try_lock() {
                guard.process_audio_block(&shared_cb, data, channels_out);
            } else {
                data.fill(0.0);
            }
        },
        |err| {
            eprintln!("CPAL stream error: {}", err);
        },
        None,
    )
}

fn build_converted_output_stream<T>(
    device: &cpal::Device,
    stream_config: &StreamConfig,
    channels_out: usize,
    dsp: &Arc<Mutex<AudioThreadDsp>>,
    shared: &Arc<SharedMixerState>,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: SizedSample + FromSample<f32>,
{
    let dsp_cb = Arc::clone(dsp);
    let shared_cb = Arc::clone(shared);
    device.build_output_stream(
        stream_config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            if let Ok(mut guard) = dsp_cb.try_lock() {
                guard.process_audio_block_converted(&shared_cb, data, channels_out);
            } else {
                data.fill(T::EQUILIBRIUM);
            }
        },
        |err| {
            eprintln!("CPAL stream error: {}", err);
        },
        None,
    )
}

fn build_stream_for_format(
    device: &cpal::Device,
    sample_format: SampleFormat,
    stream_config: &StreamConfig,
    channels_out: usize,
    dsp: &Arc<Mutex<AudioThreadDsp>>,
    shared: &Arc<SharedMixerState>,
) -> Result<cpal::Stream, String> {
    let res = match sample_format {
        SampleFormat::F32 => {
            build_f32_output_stream(device, stream_config, channels_out, dsp, shared)
        }
        SampleFormat::I32 => {
            build_converted_output_stream::<i32>(device, stream_config, channels_out, dsp, shared)
        }
        SampleFormat::I16 => {
            build_converted_output_stream::<i16>(device, stream_config, channels_out, dsp, shared)
        }
        SampleFormat::U16 => {
            build_converted_output_stream::<u16>(device, stream_config, channels_out, dsp, shared)
        }
        SampleFormat::I8 => {
            build_converted_output_stream::<i8>(device, stream_config, channels_out, dsp, shared)
        }
        SampleFormat::U8 => {
            build_converted_output_stream::<u8>(device, stream_config, channels_out, dsp, shared)
        }
        SampleFormat::F64 => {
            build_converted_output_stream::<f64>(device, stream_config, channels_out, dsp, shared)
        }
        other => {
            return Err(format!("Unsupported audio sample format: {:?}", other));
        }
    };
    res.map_err(|e| format!("Failed to build audio stream: {}", e))
}

pub(crate) fn build_and_start_audio_stream(
    use_asio: bool,
    preferred_device: Option<&str>,
    desired_buffer_size: Option<u32>,
    dsp: &Arc<Mutex<AudioThreadDsp>>,
    shared: &Arc<SharedMixerState>,
) -> Result<(cpal::Stream, f32, String), String> {
    let host = resolve_audio_host(use_asio)?;
    let device = if let Some(wanted) = preferred_device {
        let mut matched = None;
        if let Ok(devs) = host.output_devices() {
            for d in devs {
                if d.name().ok().as_deref() == Some(wanted) {
                    matched = Some(d);
                    break;
                }
            }
        }
        matched.ok_or_else(|| format!("Audio output device '{}' not found.", wanted))?
    } else {
        host.default_output_device().ok_or_else(|| {
            if use_asio {
                "No ASIO output driver found.".to_string()
            } else {
                "No Windows audio output device found.".to_string()
            }
        })?
    };

    let actual_name = device.name().unwrap_or_else(|_| {
        if use_asio {
            "Default ASIO Output".to_string()
        } else {
            "Default Audio Output".to_string()
        }
    });
    let default_cfg = device
        .default_output_config()
        .map_err(|e| format!("Audio output config error: {}", e))?;
    let sample_rate = default_cfg.sample_rate().0 as f32;
    let channels_out = default_cfg.channels() as usize;
    let sample_format = default_cfg.sample_format();

    let buffer_size = if let Some(req_frames) = desired_buffer_size {
        match default_cfg.buffer_size() {
            SupportedBufferSize::Range { min, max } => {
                BufferSize::Fixed(req_frames.clamp(*min, *max))
            }
            SupportedBufferSize::Unknown => BufferSize::Fixed(req_frames),
        }
    } else {
        BufferSize::Default
    };

    let mut stream_config = StreamConfig {
        channels: default_cfg.channels(),
        sample_rate: default_cfg.sample_rate(),
        buffer_size,
    };

    if let Ok(mut guard) = dsp.lock() {
        guard.prepare_for_audio_stream_switch(shared);
        guard.update_sample_rate(shared, sample_rate);
        guard.trigger_output_fade_in(45.0);
    }

    let stream = match build_stream_for_format(
        &device,
        sample_format,
        &stream_config,
        channels_out,
        dsp,
        shared,
    ) {
        Ok(s) => s,
        Err(first_err) if desired_buffer_size.is_some() => {
            stream_config.buffer_size = BufferSize::Default;
            build_stream_for_format(
                &device,
                sample_format,
                &stream_config,
                channels_out,
                dsp,
                shared,
            )
            .map_err(|_| first_err)?
        }
        Err(err) => return Err(err),
    };

    stream
        .play()
        .map_err(|e| format!("Failed to start audio stream: {}", e))?;

    Ok((stream, sample_rate, actual_name))
}
