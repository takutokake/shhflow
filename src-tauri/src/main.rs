// Prevents an extra console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod cleanup;
mod commands;
mod dictionary;
mod hotkey;
mod inject;
mod pipeline;
mod settings;
mod stt;
mod tray;

use tauri::Manager;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    tauri::Builder::default()
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    hotkey::on_shortcut(app, shortcut, event.state());
                })
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            commands::get_settings,
            commands::save_settings,
            commands::validate_hotkey,
            commands::list_models,
            commands::download_model,
            commands::get_history,
            commands::toggle_dictation,
            commands::cancel_dictation,
            commands::get_state,
            commands::preview_cleanup,
        ])
        .setup(|app| {
            let handle = app.handle().clone();

            // Shared settings + pipeline live in Tauri state.
            let shared = settings::shared();
            let pipeline = pipeline::Pipeline::new(handle.clone(), shared);
            app.manage(pipeline.clone());

            tray::setup(&handle)?;
            if let Err(e) = hotkey::apply(&handle) {
                // Don't crash on a bad saved hotkey; the settings UI can fix it.
                log::error!("hotkey registration failed: {e:#}");
            }
            pipeline.warm_engine();

            // First run (no model yet): open settings so the user can pick one.
            let model = pipeline.settings.read().unwrap().model.clone();
            if !stt::model_path(&model).exists() {
                tray::show_settings(&handle);
            }

            // Hide instead of close so the app keeps running in the tray.
            if let Some(win) = app.get_webview_window("settings") {
                let w = win.clone();
                win.on_window_event(move |event| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        let _ = w.hide();
                    }
                });
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error building Shhflow")
        .run(|_app, event| {
            // Keep running when all windows are hidden (tray app).
            if let tauri::RunEvent::ExitRequested { api, code, .. } = event {
                if code.is_none() {
                    api.prevent_exit();
                }
            }
        });
}
