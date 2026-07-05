//! Custom vocabulary support.
//!
//! The dictionary improves transcription accuracy through three mechanisms:
//! 1. Terms are fed to whisper as the `initial_prompt`, biasing decoding.
//! 2. After transcription, tokens that are a close fuzzy match (bounded
//!    Levenshtein distance) to a dictionary term are corrected here.
//! 3. Terms are listed in the LLM cleanup prompt so the model also fixes
//!    near-miss spellings.

/// Build the whisper `initial_prompt` from dictionary terms. Whisper treats
/// this as preceding context, so phrasing it as natural text works better
/// than a bare word list.
pub fn initial_prompt(terms: &[String]) -> Option<String> {
    if terms.is_empty() {
        return None;
    }
    // Keep the prompt bounded: whisper only uses the last ~224 tokens.
    let joined = terms
        .iter()
        .take(64)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!("Glossary: {joined}."))
}

/// Case-insensitive, punctuation-preserving fuzzy correction of a transcript
/// against dictionary terms. Single-word terms are corrected token-by-token;
/// multi-word terms are matched as sliding windows.
pub fn correct(transcript: &str, terms: &[String]) -> String {
    if terms.is_empty() || transcript.is_empty() {
        return transcript.to_string();
    }
    let single: Vec<&String> = terms.iter().filter(|t| !t.contains(' ')).collect();
    let multi: Vec<&String> = terms.iter().filter(|t| t.contains(' ')).collect();

    // Tokenize preserving whitespace so we can rebuild the string exactly.
    let mut out: Vec<String> = Vec::new();
    for piece in split_keep_ws(transcript) {
        if piece.trim().is_empty() {
            out.push(piece.to_string());
            continue;
        }
        let (core, prefix, suffix) = strip_punct(piece);
        let mut replaced = piece.to_string();
        if !core.is_empty() {
            for term in &single {
                if fuzzy_eq(core, term) {
                    if core != term.as_str() {
                        replaced = format!("{prefix}{term}{suffix}");
                    }
                    break;
                }
            }
        }
        out.push(replaced);
    }
    let mut result: String = out.concat();

    // Multi-word phrases: correct case/spelling of near-exact windows.
    for term in &multi {
        result = correct_phrase(&result, term);
    }
    result
}

/// Replace case-insensitive occurrences of `term` with its canonical casing.
fn correct_phrase(text: &str, term: &str) -> String {
    let lower_text = text.to_lowercase();
    let lower_term = term.to_lowercase();
    if lower_term.is_empty() {
        return text.to_string();
    }
    let mut result = String::with_capacity(text.len());
    let mut last = 0;
    let mut search = 0;
    while let Some(pos) = lower_text[search..].find(&lower_term) {
        let start = search + pos;
        let end = start + lower_term.len();
        // Only replace at word boundaries.
        let ok_before = start == 0
            || !lower_text[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric());
        let ok_after = end == lower_text.len()
            || !lower_text[end..].chars().next().is_some_and(|c| c.is_alphanumeric());
        if ok_before && ok_after {
            result.push_str(&text[last..start]);
            result.push_str(term);
            last = end;
        }
        search = end;
    }
    result.push_str(&text[last..]);
    result
}

fn split_keep_ws(s: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut start = 0;
    let mut in_ws: Option<bool> = None;
    for (i, c) in s.char_indices() {
        let ws = c.is_whitespace();
        match in_ws {
            Some(prev) if prev != ws => {
                pieces.push(&s[start..i]);
                start = i;
                in_ws = Some(ws);
            }
            None => in_ws = Some(ws),
            _ => {}
        }
    }
    if start < s.len() {
        pieces.push(&s[start..]);
    }
    pieces
}

/// Split a token into (core, leading punct, trailing punct).
fn strip_punct(token: &str) -> (&str, &str, &str) {
    let start = token
        .char_indices()
        .find(|(_, c)| c.is_alphanumeric())
        .map(|(i, _)| i);
    let Some(start) = start else {
        return ("", token, "");
    };
    let end = token
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_alphanumeric())
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(token.len());
    (&token[start..end], &token[..start], &token[end..])
}

/// Whether `word` should be corrected to `term`: equal case-insensitively,
/// or within a length-scaled Levenshtein distance (avoids false positives
/// on short words).
fn fuzzy_eq(word: &str, term: &str) -> bool {
    let w = word.to_lowercase();
    let t = term.to_lowercase();
    if w == t {
        return true;
    }
    let max_dist = match t.chars().count() {
        0..=4 => 0, // short terms: exact match only
        5..=7 => 1,
        _ => 2,
    };
    if max_dist == 0 {
        return false;
    }
    levenshtein_bounded(&w, &t, max_dist) <= max_dist
}

/// Levenshtein distance, early-exiting once it exceeds `bound`.
fn levenshtein_bounded(a: &str, b: &str, bound: usize) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.len().abs_diff(b.len()) > bound {
        return bound + 1;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        let mut row_min = cur[0];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
            row_min = row_min.min(cur[j]);
        }
        if row_min > bound {
            return bound + 1;
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terms(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn corrects_close_misspelling() {
        let t = terms(&["Kubernetes", "Anthropic"]);
        assert_eq!(
            correct("deploy it on kubernets today", &t),
            "deploy it on Kubernetes today"
        );
        assert_eq!(correct("I work at Anthropíc.", &t), "I work at Anthropic.");
    }

    #[test]
    fn preserves_punctuation_and_whitespace() {
        let t = terms(&["Shhflow"]);
        assert_eq!(correct("Try  shhflow, it's great!", &t), "Try  Shhflow, it's great!");
    }

    #[test]
    fn short_words_require_exact_match() {
        let t = terms(&["Rust"]);
        // "rest" is distance 1 from "rust" but too short to fuzzy-correct.
        assert_eq!(correct("take a rest", &t), "take a rest");
        assert_eq!(correct("I like rust", &t), "I like Rust");
    }

    #[test]
    fn multiword_phrase_casing() {
        let t = terms(&["Visual Studio Code"]);
        assert_eq!(
            correct("open visual studio code now", &t),
            "open Visual Studio Code now"
        );
    }

    #[test]
    fn initial_prompt_formatting() {
        assert_eq!(initial_prompt(&[]), None);
        assert_eq!(
            initial_prompt(&terms(&["Shhflow", "cpal"])).unwrap(),
            "Glossary: Shhflow, cpal."
        );
    }

    #[test]
    fn no_boundary_violation_in_phrases() {
        let t = terms(&["AI"]);
        assert_eq!(correct("maintain the chain", &t), "maintain the chain");
    }
}
