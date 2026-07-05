//! System tray / menu bar presence.

use crate::pipeline::{self, State};
use anyhow::Result;
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{TrayIcon, TrayIconBuilder},
    AppHandle, Manager,
};

const TRAY_ID: &str = "shhflow-tray";

pub fn setup(app: &AppHandle) -> Result<()> {
    let toggle = MenuItem::with_id(app, "toggle", "Start Dictation", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Shhflow", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&toggle, &settings, &separator, &quit])?;

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(app.default_window_icon().cloned().expect("bundled icon"))
        .tooltip("Shhflow — idle")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "toggle" => pipeline::from_app(app).toggle(),
            "settings" => show_settings(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;
    Ok(())
}

pub fn show_settings(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.show();
        let _ = win.set_focus();
    }
}

/// Reflect pipeline state in the tray (tooltip + menu label). Called from
/// worker threads, so the menu rebuild is dispatched to the main thread
/// (menus must only be touched there on macOS).
pub fn update_tray(app: &AppHandle, state: State) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(tray): Option<TrayIcon> = handle.tray_by_id(TRAY_ID) else {
            return;
        };
        let (tooltip, label) = match state {
            State::Idle => ("Shhflow — idle", "Start Dictation"),
            State::Recording => ("Shhflow — recording…", "Stop & Insert"),
            State::Processing => ("Shhflow — processing…", "Processing…"),
        };
        let _ = tray.set_tooltip(Some(tooltip));
        // Rebuild the menu with the updated toggle label. Menu items are
        // cheap; this avoids holding menu item handles in global state.
        let rebuild = || -> tauri::Result<()> {
            let toggle = MenuItem::with_id(
                &handle,
                "toggle",
                label,
                state != State::Processing,
                None::<&str>,
            )?;
            let settings = MenuItem::with_id(&handle, "settings", "Settings…", true, None::<&str>)?;
            let separator = PredefinedMenuItem::separator(&handle)?;
            let quit = MenuItem::with_id(&handle, "quit", "Quit Shhflow", true, None::<&str>)?;
            let menu = Menu::with_items(&handle, &[&toggle, &settings, &separator, &quit])?;
            tray.set_menu(Some(menu))
        };
        if let Err(e) = rebuild() {
            log::warn!("tray menu update failed: {e}");
        }
    });
}
