use super::sanitize::{DEFAULT_FIRST_SPEECH_CHUNK_CHARS, SpeechTextOptions, sanitize_for_speech};
use crate::voice::{MAX_TTS_TEXT_BYTES, MAX_TTS_TEXT_CHARS};

/// Sanitizes and splits text into TTS-sized chunks, keeping chunk 0 concise for fast first audio.
pub fn chunk_for_speech(input: &str, options: SpeechTextOptions) -> Vec<String> {
    let cleaned = sanitize_for_speech(input, options);
    if cleaned.trim().is_empty() {
        return Vec::new();
    }
    let max_chars = options.max_chunk_chars.clamp(1, MAX_TTS_TEXT_CHARS);
    let first_limit = max_chars.min(DEFAULT_FIRST_SPEECH_CHUNK_CHARS);
    let mut chunks: Vec<String> = Vec::new();
    let mut current = String::new();

    for paragraph in cleaned.split("\n\n") {
        let paragraph = paragraph.trim();
        if paragraph.is_empty() {
            continue;
        }
        for sentence in split_sentences(paragraph) {
            let limit = if chunks.is_empty() {
                first_limit
            } else {
                max_chars
            };
            push_sentence(&mut chunks, &mut current, sentence, limit, max_chars);
        }
        if !current.is_empty() {
            chunks.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

fn push_sentence(
    chunks: &mut Vec<String>,
    current: &mut String,
    sentence: &str,
    active_limit: usize,
    regular_limit: usize,
) {
    let sentence = sentence.trim();
    if sentence.is_empty() {
        return;
    }
    if fits_in_chunk(current, sentence, active_limit) {
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(sentence);
        return;
    }
    if !current.is_empty() {
        chunks.push(std::mem::take(current));
    }
    let next_limit = if chunks.is_empty() {
        active_limit
    } else {
        regular_limit
    };
    if is_within_limits(sentence, next_limit) {
        current.push_str(sentence);
        return;
    }
    let mut remaining = sentence;
    while !remaining.is_empty() {
        let limit = if chunks.is_empty() {
            active_limit
        } else {
            regular_limit
        };
        let (piece, rest) = split_oversized(remaining, limit);
        if !piece.is_empty() {
            chunks.push(piece.to_owned());
        }
        remaining = rest.trim_start();
    }
}

fn split_sentences(paragraph: &str) -> Vec<&str> {
    let mut sentences = Vec::new();
    let mut start = 0;
    let bytes = paragraph.as_bytes();
    let mut i = 0;

    while i < paragraph.len() {
        let ch = paragraph[i..].chars().next().unwrap_or_default();
        let next_i = i + ch.len_utf8();
        if matches!(ch, '.' | '!' | '?' | '…') && is_sentence_boundary(paragraph, i, next_i) {
            let mut end = next_i;
            while end < bytes.len() && matches!(bytes[end], b'"' | b'\'' | b')' | b']') {
                end += 1;
            }
            let piece = paragraph[start..end].trim();
            if !piece.is_empty() {
                sentences.push(piece);
            }
            start = end;
            i = end;
            continue;
        }
        i = next_i;
    }
    let tail = paragraph[start..].trim();
    if !tail.is_empty() {
        sentences.push(tail);
    }
    sentences
}

fn is_sentence_boundary(text: &str, punct_idx: usize, after_punct: usize) -> bool {
    let ch = text[punct_idx..].chars().next().unwrap_or_default();
    let mut lookahead = after_punct;
    while lookahead < text.len() && matches!(text.as_bytes()[lookahead], b'"' | b'\'' | b')' | b']')
    {
        lookahead += 1;
    }
    let at_end_or_space = lookahead >= text.len()
        || text[lookahead..]
            .chars()
            .next()
            .is_some_and(char::is_whitespace);
    if !at_end_or_space {
        return false;
    }
    if ch != '.' {
        return true;
    }
    // Avoid splitting decimals/semver like `3.14` or `v0.3.0` and common dotted abbreviations.
    let before = text[..punct_idx].chars().next_back();
    let after_raw = text[after_punct..].chars().next();
    if before.is_some_and(|c| c.is_ascii_digit()) && after_raw.is_some_and(|c| c.is_ascii_digit()) {
        return false;
    }
    let word = text[..punct_idx]
        .rsplit(|c: char| c.is_whitespace())
        .next()
        .unwrap_or("");
    !matches!(
        word.to_ascii_lowercase().as_str(),
        "e.g" | "i.e" | "mr" | "mrs" | "ms" | "dr" | "vs" | "etc"
    )
}

fn fits_in_chunk(current: &str, sentence: &str, max_chars: usize) -> bool {
    let sep = usize::from(!current.is_empty());
    let chars = current.chars().count() + sep + sentence.chars().count();
    let bytes = current.len() + sep + sentence.len();
    chars <= max_chars && bytes <= MAX_TTS_TEXT_BYTES
}

fn is_within_limits(text: &str, max_chars: usize) -> bool {
    text.chars().count() <= max_chars && text.len() <= MAX_TTS_TEXT_BYTES
}

/// Splits an oversized sentence by clause -> word -> UTF-8 char boundary.
fn split_oversized(text: &str, max_chars: usize) -> (&str, &str) {
    let hard_end = max_prefix_byte_end(text, max_chars);
    let prefix = &text[..hard_end];
    if hard_end == text.len() {
        return (prefix.trim(), "");
    }
    if let Some(pos) = find_last_clause_break(prefix) {
        return (text[..pos].trim(), &text[pos..]);
    }
    if let Some(pos) = prefix.rfind(char::is_whitespace).filter(|&p| p > 0) {
        return (text[..pos].trim(), &text[pos..]);
    }
    (prefix, &text[hard_end..])
}

fn max_prefix_byte_end(text: &str, max_chars: usize) -> usize {
    let mut end = 0;
    for (count, (idx, ch)) in text.char_indices().enumerate() {
        let next_end = idx + ch.len_utf8();
        if count >= max_chars || next_end > MAX_TTS_TEXT_BYTES {
            break;
        }
        end = next_end;
    }
    end.max(text.chars().next().map_or(0, char::len_utf8))
}

fn find_last_clause_break(prefix: &str) -> Option<usize> {
    let mut best = None;
    for (idx, ch) in prefix.char_indices() {
        if matches!(ch, ',' | ';' | ':') {
            let after = idx + ch.len_utf8();
            if prefix[after..]
                .chars()
                .next()
                .is_some_and(char::is_whitespace)
            {
                best = Some(after);
            }
        }
    }
    best.filter(|&pos| pos > 0)
}
