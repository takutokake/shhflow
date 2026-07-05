# Shhflow architecture

Design goals, in priority order:

1. **End-to-end latency < 2s** from stop-recording to text-inserted
2. **Offline STT**, no audio retention, minimal data leaving the machine
3. Lightweight always-on tray presence
4. Cross-platform: macOS, Windows, Linux

## Stack decision

**Tauri v2** (Rust core + a small webview settings window).

| Option | Verdict |
|---|---|
| **Tauri v2** ✅ | ~10–40 MB RAM idle; the hot path (audio → STT → inject) is native Rust in one process; first-class tray + global-shortcut plugins; installers for all three OSes |
| Electron | Mature, but 150–300 MB RAM for an app that's 99% idle in the tray, and the perf-critical path would cross a JS/native boundary |
| Native per-OS (Swift/C#/GTK) | Best platform integration, 3x the code and maintenance |
| Python (pystray etc.) | Fastest to prototype; packaging, tray, and key synthesis are fragile in production |

The settings UI is plain HTML/CSS/JS served from `ui/` with
`withGlobalTauri` — no Node, no bundler, no `node_modules`. The UI is a thin
veneer over Tauri commands; all logic lives in Rust.

## Pipeline

```
hotkey press ──▶ cpal capture (RAM ring buffer, device rate)
hotkey release ─▶ downmix + resample to 16 kHz mono
                 ─▶ whisper.cpp (local, greedy decode, initial_prompt = dictionary)
                 ─▶ dictionary fuzzy correction (bounded Levenshtein)
                 ─▶ cleanup: local rules ──or── Claude Haiku (falls back to rules)
                 ─▶ inject: clipboard save → set → synthesize ⌘/Ctrl+V → restore
```

States: `Idle → Recording → Processing → Idle`, broadcast to tray + UI via
`shhflow://state` events. Heavy work runs on a spawned thread; the recorder is
owned exclusively by the pipeline (`Mutex<Option<Recorder>>`).

### Latency budget (base.en, 10s utterance, 4-core laptop)

| Stage | Typical |
|---|---|
| Resample + downmix | < 5 ms |
| whisper base.en (greedy, warm model) | 300–900 ms |
| Local-rules cleanup | < 1 ms |
| LLM cleanup (Haiku, when enabled) | 500–1000 ms (2.5s timeout → fallback) |
| Paste injection | ~200 ms (incl. clipboard settle delays) |

Local-only mode lands well under 1.5 s; LLM mode usually under 2 s and
degrades gracefully (timeout → rule-based output, never a hang). The model is
pre-loaded at startup (`warm_engine`) so the first dictation doesn't pay
model-load latency (~1s for base.en).

## STT: local whisper.cpp

- `whisper-rs` bindings; models downloaded on demand from Hugging Face
  (`ggerganov/whisper.cpp`) into the platform data dir, `.part`-then-rename so
  interrupted downloads can't masquerade as models.
- **Default `base.en`** (142 MB): the best latency/accuracy tradeoff for
  English dictation on CPU. `small.en` for accuracy, `tiny.en` for old
  hardware, `large-v3-turbo` for GPU users (`--features metal|cuda`).
- `SttEngine` is a trait: a cloud streaming engine (Deepgram/Groq) can be
  added for users who prefer accuracy/long-form latency over privacy. Not
  implemented in v1 because it conflicts with the offline/no-retention
  non-negotiables.

**Tradeoff flagged:** whisper.cpp transcribes the whole utterance on stop
rather than streaming. For utterances under ~30 s this stays inside the
latency budget; true streaming (chunked decode while recording) is the main
v2 optimization if long-form dictation matters. The pipeline shape (recorder
buffer → engine) already accommodates it.

## Cleanup: rules first, LLM opt-in

- **Local rules** (default): strips whisper noise artifacts
  (`[BLANK_AUDIO]`…), filler words at word boundaries, immediate word
  repetitions; fixes space-before-punctuation, capitalizes sentence starts,
  adds terminal punctuation. Deterministic, offline, instant.
- **LLM mode**: Claude Haiku via the Messages API, temperature 0, 2.5 s
  timeout, style-conditioned system prompt (verbatim/natural/concise/formal)
  with the custom dictionary included for near-miss fixes. The prompt pins
  the model to *cleanup only* — dictated questions must not be answered.
  Any failure falls back to the rule-based output.

**Tradeoff flagged:** a local LLM (e.g. Ollama + a 3B model) would keep even
text on-device but adds hundreds of MB of RAM and 1–3 s latency on typical
machines; the API path is opt-in and text-only. An `OpenAI-compatible local
endpoint` option is a natural follow-up since the cleanup module is isolated.

## Text injection

Paste-synthesis (default): save clipboard text → set cleaned text →
synthesize the platform paste chord via `enigo` → restore the clipboard.
Constant-time for any text length and robust with IMEs/Unicode, unlike
per-character key synthesis.

| Platform | Mechanism | Caveats |
|---|---|---|
| macOS | CGEvent via enigo | requires Accessibility permission |
| Windows | SendInput | UAC-elevated windows won't accept input from a non-elevated app |
| Linux X11 | libxdo | — |
| Linux Wayland | ✗ synthetic input blocked | falls back to clipboard-copy; portal/`ydotool` integration is the tracked workaround |

Fallback ladder: paste fails → text is still on the clipboard and the tray
reports "Copied to clipboard". A `Type` mode (enigo `text()`) exists for
apps that block paste, and `ClipboardOnly` for the cautious. The modifier
key is always released even if the paste keystroke fails, so the user's
keyboard can't get stuck.

**Tradeoff flagged:** clipboard round-tripping restores *text* clipboard
content only — an image on the clipboard is lost when a paste-injection
fires. Preserving arbitrary formats needs per-platform clipboard APIs
(future work; `Type` mode avoids the issue entirely).

## Dictionary / personalization

Three reinforcement points per term:
1. whisper `initial_prompt` ("Glossary: …") biases decoding,
2. post-STT fuzzy correction — bounded Levenshtein (0 edits for ≤4 chars,
   1 for 5–7, 2 for 8+) so short words can't false-positive; multi-word
   phrases get boundary-checked case normalization,
3. the LLM cleanup prompt lists the vocabulary for near-miss fixes.

## Privacy invariants

- Audio samples live in one in-memory `Vec<f32>`, moved into the transcriber
  and dropped immediately after; there is intentionally no code path that
  writes audio to disk or network.
- Transcript history (last 10) is in-memory only for the settings UI.
- Settings JSON is chmod `0600` because it can hold the API key.
  **Tradeoff flagged:** the OS keychain (via the `keyring` crate) would be
  stronger; deferred to keep v1 dependency-light.

## Repo layout

```
ui/                     settings window (plain HTML/CSS/JS, no build step)
src-tauri/
  tauri.conf.json       window/tray/bundle config
  capabilities/         Tauri v2 ACL for the webview
  src/
    main.rs             Tauri builder, plugin + state wiring
    pipeline.rs         record→STT→clean→inject state machine
    audio.rs            cpal capture, downmix, resample (unit-tested)
    stt.rs              SttEngine trait, whisper engine, model manager
    cleanup.rs          rule-based cleanup (unit-tested) + Anthropic API
    dictionary.rs       initial_prompt + fuzzy correction (unit-tested)
    inject.rs           clipboard-paste / type / clipboard-only strategies
    hotkey.rs           global shortcut registration + hold/toggle logic
    tray.rs             tray icon, menu, state reflection
    commands.rs         Tauri commands for the settings UI
    settings.rs         config schema + JSON persistence
```

## Known gaps / next steps

- **Streaming transcription** for long-form dictation (see STT tradeoff).
- **Wayland** text injection (portal RemoteDesktop API or ydotool).
- **VAD auto-stop** (silence detection) as an alternative to hold/toggle.
- **Keychain storage** for the API key.
- **Feedback sounds** on start/stop (setting exists, playback TODO).
- **Local LLM cleanup** via an OpenAI-compatible endpoint.
- CI: GitHub Actions matrix build (`cargo test` + `tauri build`) per OS.
