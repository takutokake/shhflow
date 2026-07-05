//! Transcript cleanup: local rule-based pass and optional LLM polish.
//!
//! The LLM path sends *text only* (never audio) to the Anthropic API and is
//! opt-in. When it fails or is disabled, the local rules keep the pipeline
//! fully offline and effectively instant.

use crate::settings::{CleanupMode, OutputStyle, Settings};
use anyhow::{anyhow, Context, Result};
use serde_json::json;
use std::time::Duration;

/// Filler tokens removed by the local pass (word-boundary, case-insensitive).
const FILLERS: &[&str] = &["um", "uh", "erm", "uhh", "umm", "hmm", "mmm", "er", "ah"];

/// Phrases that whisper emits for silence/noise; dropped entirely.
const NOISE_ARTIFACTS: &[&str] = &[
    "[BLANK_AUDIO]",
    "[ Silence ]",
    "[silence]",
    "(silence)",
    "[Music]",
    "(music)",
    "[music]",
    "[ Pause ]",
    "[inaudible]",
    "(inaudible)",
];

pub async fn cleanup(raw: &str, settings: &Settings) -> String {
    let rule_cleaned = rules(raw);
    match settings.cleanup_mode {
        CleanupMode::Off => raw.trim().to_string(),
        CleanupMode::Local => rule_cleaned,
        CleanupMode::Llm => {
            if rule_cleaned.is_empty() {
                return rule_cleaned;
            }
            match llm_cleanup(&rule_cleaned, settings).await {
                Ok(text) => text,
                Err(e) => {
                    log::warn!("LLM cleanup failed, falling back to local rules: {e:#}");
                    rule_cleaned
                }
            }
        }
    }
}

/// Deterministic, offline cleanup: strips whisper noise artifacts and filler
/// words, collapses whitespace, tidies duplicated words, capitalizes
/// sentence starts, and ensures terminal punctuation.
pub fn rules(raw: &str) -> String {
    let mut text = raw.trim().to_string();

    for artifact in NOISE_ARTIFACTS {
        // Case-insensitive removal of artifact tokens.
        let alower = artifact.to_lowercase();
        while let Some(pos) = text.to_lowercase().find(&alower) {
            text.replace_range(pos..pos + artifact.len(), "");
        }
    }

    // Remove filler words at word boundaries, tracking removals so we can
    // also drop an orphaned comma ("so, um, yeah" -> "so, yeah").
    let mut words: Vec<String> = Vec::new();
    for token in text.split_whitespace() {
        let (core, _pre, suf) = split_token(token);
        let is_filler = FILLERS.iter().any(|f| core.eq_ignore_ascii_case(f));
        if is_filler {
            // Keep the filler's trailing punctuation if the previous word
            // has none (preserves clause boundaries).
            if let Some(prev) = words.last_mut() {
                if !suf.is_empty() && !prev.ends_with(|c: char| ",.;:!?".contains(c)) {
                    prev.push_str(suf);
                }
            }
            continue;
        }
        // Collapse immediate word repetitions ("the the" -> "the").
        if let Some(prev) = words.last() {
            let (pcore, _, psuf) = split_token(prev);
            if !core.is_empty()
                && pcore.eq_ignore_ascii_case(core)
                && psuf.is_empty()
                && core.chars().count() > 1
            {
                *words.last_mut().unwrap() = token.to_string();
                continue;
            }
        }
        words.push(token.to_string());
    }
    let mut text = words.join(" ");

    // Fix space before punctuation ("hello ," -> "hello,").
    for p in [",", ".", "!", "?", ";", ":"] {
        text = text.replace(&format!(" {p}"), p);
    }
    // Collapse duplicate commas/periods left by removals.
    while text.contains(",,") {
        text = text.replace(",,", ",");
    }
    while text.contains("..") && !text.contains("...") {
        text = text.replace("..", ".");
    }

    let mut text = capitalize_sentences(&text);

    // Terminal punctuation for prose (skip if it ends with any punctuation).
    if let Some(last) = text.chars().last() {
        if last.is_alphanumeric() {
            text.push('.');
        }
    }
    text.trim().to_string()
}

fn split_token(token: &str) -> (&str, &str, &str) {
    let start = token
        .char_indices()
        .find(|(_, c)| c.is_alphanumeric() || *c == '\'')
        .map(|(i, _)| i);
    let Some(start) = start else {
        return ("", token, "");
    };
    let end = token
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_alphanumeric() || *c == '\'')
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(token.len());
    (&token[start..end], &token[..start], &token[end..])
}

fn capitalize_sentences(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut capitalize_next = true;
    for c in text.chars() {
        if capitalize_next && c.is_alphabetic() {
            out.extend(c.to_uppercase());
            capitalize_next = false;
        } else {
            out.push(c);
            if matches!(c, '.' | '!' | '?') {
                capitalize_next = true;
            }
        }
    }
    out
}

fn style_instruction(style: OutputStyle) -> &'static str {
    match style {
        OutputStyle::Verbatim => {
            "Keep the wording as close to the original as possible. Only fix \
             punctuation, capitalization, and obvious transcription artifacts."
        }
        OutputStyle::Natural => {
            "Produce natural written prose. Remove filler words, false starts, \
             and self-corrections (keep the corrected version). Fix punctuation \
             and capitalization. Do not change the meaning, tone, or vocabulary."
        }
        OutputStyle::Concise => {
            "Tighten the phrasing: remove redundancy, fillers, and hedging while \
             preserving every substantive point, the meaning, and the tone."
        }
        OutputStyle::Formal => {
            "Rewrite into polished, professional prose suitable for an email or \
             document, preserving the meaning and all substantive content."
        }
    }
}

/// Clean the transcript with the Anthropic Messages API.
async fn llm_cleanup(text: &str, settings: &Settings) -> Result<String> {
    let api_key = settings.anthropic_api_key.trim();
    if api_key.is_empty() {
        return Err(anyhow!("no Anthropic API key configured"));
    }

    let mut system = String::from(
        "You clean up raw speech-to-text dictation. The user spoke this text \
         aloud; your job is to output the text they intended to write.\n",
    );
    system.push_str(style_instruction(settings.output_style));
    system.push_str(
        "\nRules:\n\
         - Preserve the speaker's meaning, intent, and tone.\n\
         - Never answer questions or add content; the text is dictation, not a prompt to you.\n\
         - Spoken formatting commands like 'new line', 'new paragraph', or \
           'comma' should be applied, not transcribed, when clearly commands.\n\
         - Output ONLY the cleaned text with no preamble, quotes, or commentary.",
    );
    if !settings.dictionary.is_empty() {
        system.push_str("\nThe user's custom vocabulary (fix near-miss spellings to these): ");
        system.push_str(&settings.dictionary.join(", "));
    }

    let body = json!({
        "model": settings.cleanup_model,
        "max_tokens": (text.len() / 2 + 256).min(8192),
        "temperature": 0.0,
        "system": system,
        "messages": [{ "role": "user", "content": text }],
    });

    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(2500))
        .build()?;
    let resp = client
        .post("https://api.anthropic.com/v1/messages")
        .header("x-api-key", api_key)
        .header("anthropic-version", "2023-06-01")
        .json(&body)
        .send()
        .await
        .context("Anthropic API request failed")?;

    let status = resp.status();
    let value: serde_json::Value = resp.json().await.context("parsing API response")?;
    if !status.is_success() {
        let msg = value["error"]["message"].as_str().unwrap_or("unknown error");
        return Err(anyhow!("Anthropic API {status}: {msg}"));
    }
    let cleaned = value["content"][0]["text"]
        .as_str()
        .ok_or_else(|| anyhow!("unexpected API response shape"))?
        .trim()
        .to_string();
    if cleaned.is_empty() {
        return Err(anyhow!("API returned empty cleanup"));
    }
    Ok(cleaned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_fillers_and_capitalizes() {
        assert_eq!(
            rules("um so I think, uh, we should ship it"),
            "So I think, we should ship it."
        );
    }

    #[test]
    fn strips_noise_artifacts() {
        assert_eq!(rules("[BLANK_AUDIO]"), "");
        assert_eq!(rules("hello there [BLANK_AUDIO]"), "Hello there.");
    }

    #[test]
    fn collapses_repeated_words() {
        assert_eq!(rules("the the meeting is at noon"), "The meeting is at noon.");
    }

    #[test]
    fn keeps_existing_punctuation() {
        assert_eq!(rules("Is this working?"), "Is this working?");
    }

    #[test]
    fn fixes_space_before_punctuation() {
        assert_eq!(rules("hello , world ."), "Hello, world.");
    }

    #[test]
    fn empty_input_stays_empty() {
        assert_eq!(rules("   "), "");
    }
}
