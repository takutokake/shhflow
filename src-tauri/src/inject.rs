//! System-wide text insertion into the currently focused app.
//!
//! Default strategy is paste-synthesis: save the clipboard, place the text,
//! synthesize Ctrl/Cmd+V, then restore the clipboard. This is constant-time
//! regardless of text length and survives non-ASCII text, unlike key-event
//! typing. A `Type` fallback exists for apps that block paste, plus a
//! `ClipboardOnly` mode.
//!
//! Platform notes:
//! - macOS: requires the Accessibility permission (System Settings →
//!   Privacy & Security → Accessibility) for synthesized key events.
//! - Windows: uses SendInput; no special permission needed.
//! - Linux: X11 via libxdo. Wayland compositors generally do not allow
//!   synthetic input from unprivileged apps — see ARCHITECTURE.md.

use crate::settings::InjectionMethod;
use anyhow::{Context, Result};
use enigo::{Direction, Enigo, Key, Keyboard, Settings as EnigoSettings};
use std::thread::sleep;
use std::time::Duration;

pub fn insert_text(text: &str, method: InjectionMethod, delay_ms: u64) -> Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    match method {
        InjectionMethod::Paste => paste(text, delay_ms),
        InjectionMethod::Type => type_text(text, delay_ms),
        InjectionMethod::ClipboardOnly => set_clipboard(text),
    }
}

fn set_clipboard(text: &str) -> Result<()> {
    let mut cb = arboard::Clipboard::new().context("opening clipboard")?;
    cb.set_text(text.to_string()).context("setting clipboard")?;
    Ok(())
}

fn paste(text: &str, delay_ms: u64) -> Result<()> {
    let mut cb = arboard::Clipboard::new().context("opening clipboard")?;
    // Best-effort save of the user's clipboard (text only; images/rich
    // content can't be round-tripped through arboard's text API).
    let saved = cb.get_text().ok();

    cb.set_text(text.to_string()).context("setting clipboard")?;
    // Give the focused app a moment; some clipboard managers need a beat
    // to observe the new content before paste fires.
    sleep(Duration::from_millis(delay_ms.max(10)));

    let result = synthesize_paste();

    // Let the target app read the clipboard before we restore it.
    sleep(Duration::from_millis(150));
    if let Some(prev) = saved {
        let _ = cb.set_text(prev);
    }
    result
}

fn synthesize_paste() -> Result<()> {
    let mut enigo = Enigo::new(&EnigoSettings::default()).context("initializing input synthesis")?;
    #[cfg(target_os = "macos")]
    let modifier = Key::Meta;
    #[cfg(not(target_os = "macos"))]
    let modifier = Key::Control;

    enigo
        .key(modifier, Direction::Press)
        .context("pressing paste modifier")?;
    let r = enigo.key(Key::Unicode('v'), Direction::Click);
    // Always release the modifier, even if 'v' failed, so we never leave
    // the user's keyboard in a stuck-modifier state.
    let release = enigo.key(modifier, Direction::Release);
    r.context("pressing V")?;
    release.context("releasing paste modifier")?;
    Ok(())
}

fn type_text(text: &str, delay_ms: u64) -> Result<()> {
    sleep(Duration::from_millis(delay_ms.max(10)));
    let mut enigo = Enigo::new(&EnigoSettings::default()).context("initializing input synthesis")?;
    enigo.text(text).context("typing text")?;
    Ok(())
}
