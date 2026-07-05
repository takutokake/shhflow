//! Speech-to-text engines and whisper model management.
//!
//! `SttEngine` is a trait so a cloud/streaming engine (e.g. Deepgram) can be
//! added later; the default engine is local whisper.cpp, which keeps audio
//! on-device and works offline.

use crate::settings::models_dir;
use anyhow::{anyhow, Context, Result};
use futures_util::StreamExt;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Mutex;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

pub trait SttEngine: Send {
    /// Transcribe mono 16 kHz f32 samples. `language` is a whisper language
    /// code or "auto"; `initial_prompt` biases decoding toward custom vocab.
    fn transcribe(
        &mut self,
        samples: &[f32],
        language: &str,
        initial_prompt: Option<&str>,
        threads: u32,
    ) -> Result<String>;
}

/// Whisper model presets: (name, download URL, approx size on disk).
pub const MODEL_PRESETS: &[(&str, &str, &str)] = &[
    (
        "tiny.en",
        "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.en.bin",
        "75 MB",
    ),
    (
        "base.en",
        "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.en.bin",
        "142 MB",
    ),
    (
        "base",
        "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin",
        "142 MB",
    ),
    (
        "small.en",
        "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.en.bin",
        "466 MB",
    ),
    (
        "small",
        "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.bin",
        "466 MB",
    ),
    (
        "medium",
        "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-medium.bin",
        "1.5 GB",
    ),
    (
        "large-v3-turbo",
        "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo.bin",
        "1.6 GB",
    ),
];

pub fn model_path(name: &str) -> PathBuf {
    models_dir().join(format!("ggml-{name}.bin"))
}

pub fn model_url(name: &str) -> Option<&'static str> {
    MODEL_PRESETS
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, url, _)| *url)
}

#[derive(Serialize, Clone)]
pub struct ModelInfo {
    pub name: String,
    pub size: String,
    pub downloaded: bool,
}

pub fn list_models() -> Vec<ModelInfo> {
    MODEL_PRESETS
        .iter()
        .map(|(name, _, size)| ModelInfo {
            name: name.to_string(),
            size: size.to_string(),
            downloaded: model_path(name).exists(),
        })
        .collect()
}

/// Download a model into the models dir, reporting progress via callback
/// (bytes_done, bytes_total). Downloads to a `.part` file then renames, so
/// partial downloads never masquerade as valid models.
pub async fn download_model(
    name: &str,
    mut progress: impl FnMut(u64, u64) + Send,
) -> Result<PathBuf> {
    let url = model_url(name).ok_or_else(|| anyhow!("unknown model preset: {name}"))?;
    let dest = model_path(name);
    if dest.exists() {
        return Ok(dest);
    }
    std::fs::create_dir_all(models_dir())?;
    let part = dest.with_extension("bin.part");

    let resp = reqwest::get(url).await.context("starting model download")?;
    if !resp.status().is_success() {
        return Err(anyhow!("model download failed: HTTP {}", resp.status()));
    }
    let total = resp.content_length().unwrap_or(0);
    let mut file = tokio::fs::File::create(&part).await?;
    let mut stream = resp.bytes_stream();
    let mut done: u64 = 0;
    use tokio::io::AsyncWriteExt;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("model download interrupted")?;
        file.write_all(&chunk).await?;
        done += chunk.len() as u64;
        progress(done, total);
    }
    file.flush().await?;
    drop(file);
    tokio::fs::rename(&part, &dest).await?;
    Ok(dest)
}

/// Local whisper.cpp engine. The context (model weights) is loaded once and
/// cached; a fresh decoding state is created per utterance.
pub struct WhisperEngine {
    ctx: WhisperContext,
    /// Model name this context was loaded from, for cache invalidation.
    pub model_name: String,
}

impl WhisperEngine {
    pub fn load(model_name: &str) -> Result<Self> {
        let path = model_path(model_name);
        if !path.exists() {
            return Err(anyhow!(
                "model '{model_name}' is not downloaded yet (expected at {})",
                path.display()
            ));
        }
        let params = WhisperContextParameters::default();
        let ctx = WhisperContext::new_with_params(
            path.to_str().ok_or_else(|| anyhow!("non-UTF8 model path"))?,
            params,
        )
        .map_err(|e| anyhow!("loading whisper model: {e}"))?;
        Ok(Self {
            ctx,
            model_name: model_name.to_string(),
        })
    }
}

impl SttEngine for WhisperEngine {
    fn transcribe(
        &mut self,
        samples: &[f32],
        language: &str,
        initial_prompt: Option<&str>,
        threads: u32,
    ) -> Result<String> {
        // Whisper needs at least ~1s of audio to produce anything useful.
        if samples.len() < 8000 {
            return Ok(String::new());
        }
        let mut state = self
            .ctx
            .create_state()
            .map_err(|e| anyhow!("creating whisper state: {e}"))?;

        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        let n_threads = if threads == 0 {
            (std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4) as i32).min(8)
        } else {
            threads as i32
        };
        params.set_n_threads(n_threads);
        if language != "auto" && !language.is_empty() {
            params.set_language(Some(language));
        }
        if let Some(prompt) = initial_prompt {
            params.set_initial_prompt(prompt);
        }
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_token_timestamps(false);
        params.set_suppress_blank(true);
        params.set_no_context(true);

        state
            .full(params, samples)
            .map_err(|e| anyhow!("whisper inference failed: {e}"))?;

        let mut text = String::new();
        for segment in state.as_iter() {
            match segment.to_str_lossy() {
                Ok(s) => text.push_str(&s),
                Err(e) => log::warn!("skipping unreadable segment: {e}"),
            }
        }
        Ok(text.trim().to_string())
    }
}

/// Lazily-loaded, cached engine shared by the pipeline. Reloads when the
/// configured model changes.
pub struct EngineCache(Mutex<Option<WhisperEngine>>);

impl EngineCache {
    pub fn new() -> Self {
        Self(Mutex::new(None))
    }

    pub fn transcribe(
        &self,
        model_name: &str,
        samples: &[f32],
        language: &str,
        initial_prompt: Option<&str>,
        threads: u32,
    ) -> Result<String> {
        let mut guard = self.0.lock().unwrap();
        let needs_load = guard
            .as_ref()
            .map(|e| e.model_name != model_name)
            .unwrap_or(true);
        if needs_load {
            log::info!("loading whisper model '{model_name}'");
            *guard = Some(WhisperEngine::load(model_name)?);
        }
        guard
            .as_mut()
            .unwrap()
            .transcribe(samples, language, initial_prompt, threads)
    }

    /// Preload the model so the first dictation doesn't pay load latency.
    pub fn warm(&self, model_name: &str) -> Result<()> {
        let mut guard = self.0.lock().unwrap();
        let needs_load = guard
            .as_ref()
            .map(|e| e.model_name != model_name)
            .unwrap_or(true);
        if needs_load {
            *guard = Some(WhisperEngine::load(model_name)?);
        }
        Ok(())
    }
}
