//! Persistent app settings, stored as JSON in the platform config dir.
//!
//! Only text/config is persisted. Audio is never written to disk, and
//! transcripts are kept in memory only (see `pipeline::History`).

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HotkeyMode {
    /// Hold the hotkey to record, release to transcribe ("push-to-talk").
    Hold,
    /// Tap once to start, tap again to stop.
    Toggle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupMode {
    /// Insert the raw whisper transcript as-is.
    Off,
    /// Local rule-based cleanup only (filler words, spacing). Fully offline.
    Local,
    /// LLM cleanup via the Anthropic API, falling back to `Local` on error.
    Llm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputStyle {
    /// Keep wording as close to what was said as possible.
    Verbatim,
    /// Natural prose: drop fillers/repairs, fix punctuation (default).
    Natural,
    /// Tighten phrasing while preserving meaning.
    Concise,
    /// Professional tone for emails/documents.
    Formal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InjectionMethod {
    /// Set clipboard, synthesize Ctrl/Cmd+V, restore clipboard. Fast, robust.
    Paste,
    /// Synthesize individual key events. Slower, but works in apps that
    /// block paste; leaves the clipboard untouched.
    Type,
    /// Copy to clipboard only; user pastes manually.
    ClipboardOnly,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Global shortcut in tauri parlance, e.g. "ctrl+alt+space".
    pub hotkey: String,
    pub hotkey_mode: HotkeyMode,
    /// Whisper language code ("auto" for autodetect, "en", "ja", ...).
    pub language: String,
    /// Whisper model preset name, see `stt::MODEL_PRESETS`.
    pub model: String,
    /// Number of CPU threads for whisper (0 = auto).
    pub stt_threads: u32,
    pub cleanup_mode: CleanupMode,
    pub output_style: OutputStyle,
    /// Anthropic API key for LLM cleanup. Stored in the settings file with
    /// 0600 permissions; see ARCHITECTURE.md for the keychain tradeoff.
    pub anthropic_api_key: String,
    pub cleanup_model: String,
    pub injection_method: InjectionMethod,
    /// Milliseconds to wait after focusing before synthesizing paste.
    pub inject_delay_ms: u64,
    /// Custom vocabulary: names, jargon, spellings to bias transcription.
    pub dictionary: Vec<String>,
    /// Play a subtle feedback sound on start/stop (not yet implemented).
    pub sounds: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: default_hotkey(),
            hotkey_mode: HotkeyMode::Hold,
            language: "auto".into(),
            model: "base.en".into(),
            stt_threads: 0,
            cleanup_mode: CleanupMode::Local,
            output_style: OutputStyle::Natural,
            anthropic_api_key: String::new(),
            cleanup_model: "claude-haiku-4-5".into(),
            injection_method: InjectionMethod::Paste,
            inject_delay_ms: 50,
            dictionary: Vec::new(),
            sounds: true,
        }
    }
}

fn default_hotkey() -> String {
    // Alt+Space is available on all three platforms and easy to hold.
    "alt+space".into()
}

pub fn config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("shhflow")
}

pub fn settings_path() -> PathBuf {
    config_dir().join("settings.json")
}

/// Directory for downloaded whisper models (data dir, can be large).
pub fn models_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("shhflow")
        .join("models")
}

pub fn load() -> Settings {
    let path = settings_path();
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
            log::warn!("settings parse error ({e}), using defaults");
            Settings::default()
        }),
        Err(_) => Settings::default(),
    }
}

pub fn save(settings: &Settings) -> Result<()> {
    let path = settings_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(settings)?;
    std::fs::write(&path, json).context("writing settings file")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // API key lives in this file; restrict to owner.
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Shared, thread-safe handle to settings used across the app.
pub type SharedSettings = Arc<RwLock<Settings>>;

pub fn shared() -> SharedSettings {
    Arc::new(RwLock::new(load()))
}
