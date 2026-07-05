//! Tauri commands invoked by the settings UI.

use crate::pipeline::{self, ResultEvent};
use crate::{cleanup, hotkey, settings, stt};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

type CmdResult<T> = Result<T, String>;

fn err_str(e: impl std::fmt::Display) -> String {
    format!("{e}")
}

#[tauri::command]
pub fn get_settings(app: AppHandle) -> settings::Settings {
    pipeline::from_app(&app).settings.read().unwrap().clone()
}

#[tauri::command]
pub fn save_settings(app: AppHandle, new_settings: settings::Settings) -> CmdResult<()> {
    let pipeline = pipeline::from_app(&app);
    let hotkey_changed;
    let model_changed;
    {
        let mut s = pipeline.settings.write().unwrap();
        hotkey_changed = s.hotkey != new_settings.hotkey;
        model_changed = s.model != new_settings.model;
        *s = new_settings;
        settings::save(&s).map_err(err_str)?;
    }
    if hotkey_changed {
        hotkey::apply(&app).map_err(err_str)?;
    }
    if model_changed {
        pipeline.warm_engine();
    }
    Ok(())
}

/// Validate a hotkey string without applying it.
#[tauri::command]
pub fn validate_hotkey(hotkey: String) -> CmdResult<()> {
    hotkey
        .parse::<tauri_plugin_global_shortcut::Shortcut>()
        .map(|_| ())
        .map_err(err_str)
}

#[tauri::command]
pub fn list_models() -> Vec<stt::ModelInfo> {
    stt::list_models()
}

#[derive(Serialize, Clone)]
struct DownloadProgress {
    model: String,
    done: u64,
    total: u64,
}

#[tauri::command]
pub async fn download_model(app: AppHandle, model: String) -> CmdResult<()> {
    let emit_app = app.clone();
    let name = model.clone();
    let mut last_emit = std::time::Instant::now();
    stt::download_model(&model, move |done, total| {
        // Throttle progress events to ~5/s.
        if last_emit.elapsed().as_millis() > 200 || done == total {
            let _ = emit_app.emit(
                "shhflow://download-progress",
                DownloadProgress {
                    model: name.clone(),
                    done,
                    total,
                },
            );
            last_emit = std::time::Instant::now();
        }
    })
    .await
    .map_err(err_str)?;
    pipeline::from_app(&app).warm_engine();
    Ok(())
}

#[tauri::command]
pub fn get_history(app: AppHandle) -> Vec<ResultEvent> {
    pipeline::from_app(&app).history.snapshot()
}

#[tauri::command]
pub fn toggle_dictation(app: AppHandle) {
    pipeline::from_app(&app).toggle();
}

#[tauri::command]
pub fn cancel_dictation(app: AppHandle) {
    pipeline::from_app(&app).cancel();
}

#[tauri::command]
pub fn get_state(app: AppHandle) -> pipeline::State {
    pipeline::from_app(&app).state()
}

/// Preview the local rule-based cleanup on sample text (settings UI helper).
#[tauri::command]
pub fn preview_cleanup(text: String) -> String {
    cleanup::rules(&text)
}
