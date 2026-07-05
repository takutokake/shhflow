//! Dictation pipeline: record → transcribe → clean → inject.
//!
//! State machine driven by the global hotkey (and tray/UI). All heavy work
//! happens off the main thread; state transitions are broadcast to the UI
//! and tray as `shhflow://state` events.

use crate::{audio, cleanup, dictionary, inject, settings, stt};
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Idle,
    Recording,
    Processing,
}

#[derive(Serialize, Clone)]
pub struct StateEvent {
    pub state: State,
    pub detail: String,
}

#[derive(Serialize, Clone)]
pub struct ResultEvent {
    pub raw: String,
    pub cleaned: String,
    pub stt_ms: u128,
    pub cleanup_ms: u128,
    pub total_ms: u128,
    pub injected: bool,
    pub error: Option<String>,
}

/// Recent dictation results, kept in memory only (never persisted) so the
/// settings UI can show what was heard without violating no-retention.
pub struct History(Mutex<VecDeque<ResultEvent>>);

impl History {
    fn new() -> Self {
        Self(Mutex::new(VecDeque::with_capacity(16)))
    }
    fn push(&self, r: ResultEvent) {
        let mut h = self.0.lock().unwrap();
        if h.len() >= 10 {
            h.pop_front();
        }
        h.push_back(r);
    }
    pub fn snapshot(&self) -> Vec<ResultEvent> {
        self.0.lock().unwrap().iter().cloned().collect()
    }
}

pub struct Pipeline {
    pub settings: settings::SharedSettings,
    engine: Arc<stt::EngineCache>,
    recorder: Mutex<Option<audio::Recorder>>,
    state: Mutex<State>,
    pub history: History,
    app: AppHandle,
}

impl Pipeline {
    pub fn new(app: AppHandle, shared: settings::SharedSettings) -> Arc<Self> {
        Arc::new(Self {
            settings: shared,
            engine: Arc::new(stt::EngineCache::new()),
            recorder: Mutex::new(None),
            state: Mutex::new(State::Idle),
            history: History::new(),
            app,
        })
    }

    pub fn state(&self) -> State {
        *self.state.lock().unwrap()
    }

    fn set_state(&self, state: State, detail: impl Into<String>) {
        *self.state.lock().unwrap() = state;
        let event = StateEvent {
            state,
            detail: detail.into(),
        };
        let _ = self.app.emit("shhflow://state", &event);
        crate::tray::update_tray(&self.app, state);
    }

    /// Preload the whisper model in the background at startup.
    pub fn warm_engine(self: &Arc<Self>) {
        let engine = self.engine.clone();
        let model = self.settings.read().unwrap().model.clone();
        std::thread::spawn(move || {
            if let Err(e) = engine.warm(&model) {
                log::warn!("model warm-up skipped: {e:#}");
            }
        });
    }

    /// Hotkey pressed (hold mode) or toggled on.
    pub fn start_recording(self: &Arc<Self>) {
        let mut rec = self.recorder.lock().unwrap();
        if rec.is_some() {
            return; // already recording
        }
        match audio::Recorder::start() {
            Ok(r) => {
                *rec = Some(r);
                drop(rec);
                self.set_state(State::Recording, "Listening…");
            }
            Err(e) => {
                drop(rec);
                log::error!("could not start recording: {e:#}");
                self.set_state(State::Idle, format!("Mic error: {e}"));
            }
        }
    }

    /// Hotkey released (hold mode) or toggled off: transcribe + clean + inject.
    pub fn stop_and_process(self: &Arc<Self>) {
        let Some(recorder) = self.recorder.lock().unwrap().take() else {
            return; // not recording
        };
        // Ignore accidental taps shorter than 300ms in hold mode.
        if recorder.elapsed_secs() < 0.3 {
            self.set_state(State::Idle, "Too short, ignored");
            return;
        }
        self.set_state(State::Processing, "Transcribing…");

        let this = self.clone();
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let samples = match recorder.stop() {
                Ok(s) => s,
                Err(e) => {
                    log::error!("recorder stop failed: {e:#}");
                    this.set_state(State::Idle, format!("Audio error: {e}"));
                    return;
                }
            };

            let (model, language, threads, dict, method, delay, snapshot) = {
                let s = this.settings.read().unwrap();
                (
                    s.model.clone(),
                    s.language.clone(),
                    s.stt_threads,
                    s.dictionary.clone(),
                    s.injection_method,
                    s.inject_delay_ms,
                    s.clone(),
                )
            };

            let prompt = dictionary::initial_prompt(&dict);
            let stt_started = std::time::Instant::now();
            let raw = match this.engine.transcribe(
                &model,
                &samples,
                &language,
                prompt.as_deref(),
                threads,
            ) {
                Ok(t) => t,
                Err(e) => {
                    log::error!("transcription failed: {e:#}");
                    this.set_state(State::Idle, format!("STT error: {e}"));
                    this.history.push(ResultEvent {
                        raw: String::new(),
                        cleaned: String::new(),
                        stt_ms: 0,
                        cleanup_ms: 0,
                        total_ms: started.elapsed().as_millis(),
                        injected: false,
                        error: Some(format!("{e}")),
                    });
                    return;
                }
            };
            // Samples are dropped here — audio existed only in memory.
            drop(samples);
            let stt_ms = stt_started.elapsed().as_millis();

            // Dictionary fuzzy correction before cleanup.
            let raw = dictionary::correct(&raw, &dict);

            this.set_state(State::Processing, "Cleaning up…");
            let cleanup_started = std::time::Instant::now();
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            let cleaned = rt.block_on(cleanup::cleanup(&raw, &snapshot));
            let cleanup_ms = cleanup_started.elapsed().as_millis();

            let mut injected = false;
            let mut error = None;
            if cleaned.is_empty() {
                this.set_state(State::Idle, "Heard nothing");
            } else {
                match inject::insert_text(&cleaned, method, delay) {
                    Ok(()) => {
                        injected = true;
                        this.set_state(State::Idle, "Inserted");
                    }
                    Err(e) => {
                        log::error!("text injection failed: {e:#}");
                        error = Some(format!("{e}"));
                        // Fall back to clipboard so the text isn't lost.
                        let _ = inject::insert_text(
                            &cleaned,
                            crate::settings::InjectionMethod::ClipboardOnly,
                            0,
                        );
                        this.set_state(State::Idle, "Copied to clipboard (injection failed)");
                    }
                }
            }

            let result = ResultEvent {
                raw,
                cleaned,
                stt_ms,
                cleanup_ms,
                total_ms: started.elapsed().as_millis(),
                injected,
                error,
            };
            let _ = this.app.emit("shhflow://result", &result);
            this.history.push(result);
        });
    }

    /// Toggle for tray/UI button and toggle-mode hotkey.
    pub fn toggle(self: &Arc<Self>) {
        match self.state() {
            State::Recording => self.stop_and_process(),
            State::Idle => self.start_recording(),
            State::Processing => {} // busy; ignore
        }
    }

    /// Cancel a recording without transcribing (Esc-like).
    pub fn cancel(self: &Arc<Self>) {
        if let Some(recorder) = self.recorder.lock().unwrap().take() {
            let _ = recorder.stop();
            self.set_state(State::Idle, "Cancelled");
        }
    }
}

/// Convenience accessor from Tauri state.
pub fn from_app(app: &AppHandle) -> Arc<Pipeline> {
    app.state::<Arc<Pipeline>>().inner().clone()
}
