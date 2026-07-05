//! Global hotkey registration and the hold/toggle state machine.

use crate::pipeline::{self, State};
use crate::settings::HotkeyMode;
use anyhow::{anyhow, Result};
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

/// (Re-)register the global shortcut from current settings, unregistering
/// everything first so hotkey changes apply atomically.
pub fn apply(app: &AppHandle) -> Result<()> {
    let gs = app.global_shortcut();
    gs.unregister_all()
        .map_err(|e| anyhow!("unregistering shortcuts: {e}"))?;

    let hotkey = {
        let pipeline = pipeline::from_app(app);
        let s = pipeline.settings.read().unwrap();
        s.hotkey.clone()
    };
    let shortcut: Shortcut = hotkey
        .parse()
        .map_err(|e| anyhow!("invalid hotkey '{hotkey}': {e}"))?;
    gs.register(shortcut)
        .map_err(|e| anyhow!("registering hotkey '{hotkey}': {e}"))?;
    log::info!("global hotkey registered: {hotkey}");
    Ok(())
}

/// Handler wired into the global-shortcut plugin at startup.
pub fn on_shortcut(app: &AppHandle, _shortcut: &Shortcut, state: ShortcutState) {
    let pipeline = pipeline::from_app(app);
    let mode = pipeline.settings.read().unwrap().hotkey_mode;
    match (mode, state) {
        (HotkeyMode::Hold, ShortcutState::Pressed) => pipeline.start_recording(),
        (HotkeyMode::Hold, ShortcutState::Released) => {
            if pipeline.state() == State::Recording {
                pipeline.stop_and_process();
            }
        }
        (HotkeyMode::Toggle, ShortcutState::Pressed) => pipeline.toggle(),
        (HotkeyMode::Toggle, ShortcutState::Released) => {}
    }
}
