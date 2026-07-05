//! Microphone capture via cpal.
//!
//! Privacy invariant: captured samples live only in an in-memory buffer that
//! is moved into the transcriber and dropped immediately afterwards. Nothing
//! is ever written to disk.

use anyhow::{anyhow, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Whisper's expected input format.
pub const WHISPER_SAMPLE_RATE: u32 = 16_000;

/// Hard cap on recording length to bound memory (10 min at 48kHz stereo f32
/// is ~230 MB; we cap well below that).
const MAX_RECORD_SECS: u32 = 300;

pub struct Recorder {
    stream: Option<cpal::Stream>,
    buffer: Arc<Mutex<Vec<f32>>>,
    overflowed: Arc<AtomicBool>,
    sample_rate: u32,
    channels: u16,
}

// cpal::Stream is !Send on some platforms; the Recorder is confined to the
// audio thread by the pipeline (see pipeline.rs), which owns it exclusively.
unsafe impl Send for Recorder {}

impl Recorder {
    /// Open the default input device and start capturing immediately.
    pub fn start() -> Result<Self> {
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or_else(|| anyhow!("no microphone found"))?;
        let config = device
            .default_input_config()
            .context("querying default input config")?;
        let sample_rate = config.sample_rate();
        let channels = config.channels();
        let sample_format = config.sample_format();
        let stream_config: cpal::StreamConfig = config.into();
        let max_samples = (sample_rate as usize)
            .saturating_mul(channels as usize)
            .saturating_mul(MAX_RECORD_SECS as usize);

        let buffer = Arc::new(Mutex::new(Vec::<f32>::with_capacity(
            sample_rate as usize * channels as usize * 10,
        )));
        let overflowed = Arc::new(AtomicBool::new(false));

        let buf = buffer.clone();
        let over = overflowed.clone();
        let err_fn = |e| log::error!("audio stream error: {e}");

        let stream = match sample_format {
            cpal::SampleFormat::F32 => device.build_input_stream(
                stream_config,
                move |data: &[f32], _| push_samples(&buf, &over, data, max_samples),
                err_fn,
                None,
            )?,
            cpal::SampleFormat::I16 => device.build_input_stream(
                stream_config,
                move |data: &[i16], _| {
                    let f: Vec<f32> = data.iter().map(|&s| s as f32 / 32768.0).collect();
                    push_samples(&buf, &over, &f, max_samples)
                },
                err_fn,
                None,
            )?,
            cpal::SampleFormat::U16 => device.build_input_stream(
                stream_config,
                move |data: &[u16], _| {
                    let f: Vec<f32> =
                        data.iter().map(|&s| (s as f32 - 32768.0) / 32768.0).collect();
                    push_samples(&buf, &over, &f, max_samples)
                },
                err_fn,
                None,
            )?,
            other => return Err(anyhow!("unsupported sample format: {other:?}")),
        };
        stream.play().context("starting audio stream")?;

        Ok(Self {
            stream: Some(stream),
            buffer,
            overflowed,
            sample_rate,
            channels,
        })
    }

    /// Stop capturing and return mono 16 kHz samples ready for whisper.
    pub fn stop(mut self) -> Result<Vec<f32>> {
        // Dropping the stream stops capture and releases the device.
        self.stream.take();
        if self.overflowed.load(Ordering::Relaxed) {
            log::warn!("recording hit the {MAX_RECORD_SECS}s cap; tail was dropped");
        }
        let raw = std::mem::take(&mut *self.buffer.lock().unwrap());
        let mono = downmix(&raw, self.channels);
        Ok(resample_linear(&mono, self.sample_rate, WHISPER_SAMPLE_RATE))
    }

    /// Seconds of audio captured so far.
    pub fn elapsed_secs(&self) -> f32 {
        let len = self.buffer.lock().unwrap().len();
        len as f32 / (self.sample_rate as f32 * self.channels as f32)
    }
}

fn push_samples(
    buf: &Mutex<Vec<f32>>,
    overflowed: &AtomicBool,
    data: &[f32],
    max_samples: usize,
) {
    let mut b = buf.lock().unwrap();
    let room = max_samples.saturating_sub(b.len());
    if room == 0 {
        overflowed.store(true, Ordering::Relaxed);
        return;
    }
    b.extend_from_slice(&data[..data.len().min(room)]);
}

/// Average interleaved channels down to mono.
pub fn downmix(samples: &[f32], channels: u16) -> Vec<f32> {
    if channels <= 1 {
        return samples.to_vec();
    }
    let ch = channels as usize;
    samples
        .chunks_exact(ch)
        .map(|frame| frame.iter().sum::<f32>() / ch as f32)
        .collect()
}

/// Linear-interpolation resampler. Adequate for speech into whisper (which
/// mel-filters the signal anyway); avoids pulling in a DSP dependency.
pub fn resample_linear(input: &[f32], from_rate: u32, to_rate: u32) -> Vec<f32> {
    if from_rate == to_rate || input.is_empty() {
        return input.to_vec();
    }
    let ratio = from_rate as f64 / to_rate as f64;
    let out_len = ((input.len() as f64) / ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos as usize;
        let frac = (pos - idx as f64) as f32;
        let a = input[idx];
        let b = *input.get(idx + 1).unwrap_or(&a);
        out.push(a + (b - a) * frac);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downmix_stereo_averages() {
        let s = [1.0, 0.0, 0.5, 0.5, -1.0, 1.0];
        assert_eq!(downmix(&s, 2), vec![0.5, 0.5, 0.0]);
    }

    #[test]
    fn downmix_mono_passthrough() {
        let s = [0.1, 0.2];
        assert_eq!(downmix(&s, 1), s.to_vec());
    }

    #[test]
    fn resample_halves_length() {
        let input: Vec<f32> = (0..1000).map(|i| i as f32).collect();
        let out = resample_linear(&input, 32_000, 16_000);
        assert_eq!(out.len(), 500);
        // Linearly increasing signal stays linear after resampling.
        assert!((out[10] - 20.0).abs() < 1e-3);
    }

    #[test]
    fn resample_identity() {
        let input = vec![0.5f32; 100];
        assert_eq!(resample_linear(&input, 16_000, 16_000).len(), 100);
    }
}
