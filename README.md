# Shhflow

Cross-platform voice dictation, WisprFlow-style: **hold a key anywhere, speak,
and clean text appears in whatever app has focus.**

- 🎙 **Global hotkey** — hold-to-talk or tap-to-toggle, from any application
- 🧠 **Local speech-to-text** — whisper.cpp on-device: offline, free, private
- ✨ **AI cleanup** — filler words, punctuation, and formatting fixed by local
  rules (offline) or Claude Haiku (opt-in, text only)
- ⌨️ **System-wide insertion** — text is pasted directly into the focused
  field; your clipboard is restored afterwards
- 🫥 **Tray app** — no dock/taskbar clutter; a small settings window when you
  need it
- 📖 **Personal dictionary** — names and jargon bias transcription and get
  auto-corrected in output
- 🔒 **No audio retention** — audio lives only in RAM and is dropped the
  moment transcription finishes; nothing is ever written to disk or uploaded

See [ARCHITECTURE.md](ARCHITECTURE.md) for design decisions and tradeoffs.

## Building

Prerequisites: [Rust](https://rustup.rs) (1.82+), CMake, and a C/C++
toolchain (whisper.cpp is compiled from source). No Node.js required — the UI
is plain HTML/JS served by Tauri.

Platform packages:

- **macOS**: Xcode command line tools (`xcode-select --install`)
- **Windows**: Visual Studio Build Tools (Desktop C++), WebView2 (preinstalled on Win 11)
- **Linux (Debian/Ubuntu)**:
  ```sh
  sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev \
       librsvg2-dev libasound2-dev libxdo-dev cmake build-essential
  ```

Then:

```sh
cargo install tauri-cli --version '^2'   # once
cd src-tauri
cargo tauri dev      # run in dev mode
cargo tauri build    # produce installers (dmg/msi/deb/rpm/AppImage)
```

GPU-accelerated STT (optional): build with `--features metal` (macOS) or
`--features cuda` (NVIDIA).

## First run

1. The settings window opens automatically; pick a whisper model and press
   **Download model** (`base.en`, 142 MB, is the recommended starting point —
   `small.en` if you have CPU headroom and want better accuracy).
2. Set your hotkey (default **Alt+Space**, hold-to-talk).
3. Hold the hotkey, speak, release. Cleaned text is inserted at your cursor.

### Platform permissions

- **macOS**: grant *Microphone* and *Accessibility* (for synthesized paste)
  when prompted — System Settings → Privacy & Security.
- **Windows**: no special permissions.
- **Linux**: works on X11. On Wayland, synthetic input is blocked by most
  compositors; Shhflow falls back to copying the result to the clipboard
  (see ARCHITECTURE.md for details and planned workarounds).

## AI cleanup modes

| Mode | Where it runs | Latency | Notes |
|---|---|---|---|
| Off | — | 0 ms | raw whisper output |
| Local rules | on-device | ~0 ms | fillers, duplicate words, punctuation spacing, capitalization |
| LLM | Anthropic API | ~0.5–1 s | best quality; needs an API key; only text is sent, and it falls back to local rules on any error |

## Privacy

- Audio: RAM only, never persisted, never uploaded. Local STT means dictation
  works fully offline.
- Transcripts: the "Recent dictations" list is in-memory only and cleared on
  quit.
- If (and only if) you enable LLM cleanup, transcript **text** is sent to the
  Anthropic API over TLS.
- The Anthropic API key is stored in the settings file with `0600`
  permissions (`~/.config/shhflow/settings.json` on Linux).

## Development

```sh
cd src-tauri
cargo test        # unit tests (resampler, dictionary correction, cleanup rules)
cargo check       # type-check without a full build
```
