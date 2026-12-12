use super::blocks::{
    collapse_spaces, ensure_terminal_pause, is_closing_fence, is_horizontal_rule, is_table_divider,
    parse_fence, speak_table_row, strip_blockquotes, strip_heading, strip_list_marker,
};
use super::inline::clean_inline;

pub const DEFAULT_SPEECH_CHUNK_CHARS: usize = 360;
pub const DEFAULT_FIRST_SPEECH_CHUNK_CHARS: usize = 180;
pub const DEFAULT_SPEECH_MAX_TOTAL_CHARS: usize = 12_000;

const CODE_OMITTED: &str = "Code block omitted.";
const TABLE_OMITTED: &str = "Table omitted.";
const TRUNCATED_SUFFIX: &str = "Response truncated for speech.";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpeechTextOptions {
    pub skip_code_blocks: bool,
    pub max_chunk_chars: usize,
    pub max_total_chars: usize,
}

impl Default for SpeechTextOptions {
    fn default() -> Self {
        Self {
            skip_code_blocks: true,
            max_chunk_chars: DEFAULT_SPEECH_CHUNK_CHARS,
            max_total_chars: DEFAULT_SPEECH_MAX_TOTAL_CHARS,
        }
    }
}

/// Converts markdown/assistant text into concise plain text suitable for speech synthesis.
pub fn sanitize_for_speech(input: &str, options: SpeechTextOptions) -> String {
    if options.max_total_chars == 0 {
        return String::new();
    }
    let max_raw_bytes = options
        .max_total_chars
        .saturating_mul(16)
        .clamp(64 * 1024, 512 * 1024);
    let (bounded_input, was_raw_clipped) = clip_raw_utf8(input, max_raw_bytes);
    let normalized = strip_controls_and_normalize(bounded_input);
    let lines: Vec<&str> = normalized.lines().collect();
    let mut paragraphs: Vec<String> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut idx = 0;

    while idx < lines.len() {
        let line = lines[idx];
        if let Some((fence_ch, fence_len)) = parse_fence(line) {
            idx += 1;
            let mut body = Vec::new();
            while idx < lines.len() && !is_closing_fence(lines[idx], fence_ch, fence_len) {
                body.push(lines[idx]);
                idx += 1;
            }
            if idx < lines.len() {
                idx += 1;
            }
            if options.skip_code_blocks {
                flush_paragraph(&mut paragraphs, &mut current);
                if paragraphs.last().map(String::as_str) != Some(CODE_OMITTED) {
                    paragraphs.push(CODE_OMITTED.to_owned());
                }
            } else {
                for code_line in body {
                    let cleaned = collapse_spaces(code_line);
                    if !cleaned.is_empty() {
                        current.push(cleaned);
                    }
                }
            }
            continue;
        }

        if line.contains('|')
            && lines
                .get(idx + 1)
                .is_some_and(|next| is_table_divider(next))
        {
            flush_paragraph(&mut paragraphs, &mut current);
            let mut rows = vec![line];
            idx += 2;
            while idx < lines.len()
                && !lines[idx].trim().is_empty()
                && lines[idx].contains('|')
                && !is_table_divider(lines[idx])
            {
                rows.push(lines[idx]);
                idx += 1;
            }
            if rows.len() > 4 {
                if paragraphs.last().map(String::as_str) != Some(TABLE_OMITTED) {
                    paragraphs.push(TABLE_OMITTED.to_owned());
                }
            } else {
                for row in rows {
                    let spoken = speak_table_row(row);
                    if !spoken.is_empty() {
                        current.push(spoken);
                    }
                }
                flush_paragraph(&mut paragraphs, &mut current);
            }
            continue;
        }

        let trimmed = line.trim();
        if trimmed.is_empty() || is_horizontal_rule(trimmed) || is_table_divider(trimmed) {
            flush_paragraph(&mut paragraphs, &mut current);
            idx += 1;
            continue;
        }

        let unquoted = strip_blockquotes(trimmed);
        if let Some(heading) = strip_heading(unquoted) {
            flush_paragraph(&mut paragraphs, &mut current);
            let cleaned = clean_inline(heading);
            if !cleaned.is_empty() {
                paragraphs.push(ensure_terminal_pause(&cleaned));
            }
            idx += 1;
            continue;
        }

        let body = strip_list_marker(unquoted);
        let cleaned = clean_inline(body);
        if !cleaned.is_empty() {
            current.push(cleaned);
        }
        idx += 1;
    }

    flush_paragraph(&mut paragraphs, &mut current);
    let joined = paragraphs.join("\n\n");
    truncate_total(&joined, options.max_total_chars, was_raw_clipped)
}

fn clip_raw_utf8(input: &str, max_bytes: usize) -> (&str, bool) {
    if input.len() <= max_bytes {
        return (input, false);
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    (&input[..end], true)
}

fn strip_controls_and_normalize(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\n' | '\t' => out.push(ch),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn flush_paragraph(paragraphs: &mut Vec<String>, current: &mut Vec<String>) {
    if !current.is_empty() {
        paragraphs.push(current.join(" "));
        current.clear();
    }
}

fn truncate_total(text: &str, max_total_chars: usize, force_suffix: bool) -> String {
    if max_total_chars == 0 {
        return String::new();
    }
    if !force_suffix && text.chars().count() <= max_total_chars {
        return text.to_owned();
    }
    let suffix_chars = TRUNCATED_SUFFIX.chars().count();
    if max_total_chars <= suffix_chars + 1 {
        return TRUNCATED_SUFFIX.chars().take(max_total_chars).collect();
    }
    let budget = max_total_chars - suffix_chars - 1;
    let prefix = take_prefix_at_boundary(text, budget);
    if prefix.is_empty() {
        TRUNCATED_SUFFIX.to_owned()
    } else {
        format!("{prefix} {TRUNCATED_SUFFIX}")
    }
}

fn take_prefix_at_boundary(text: &str, max_chars: usize) -> &str {
    let mut cutoff = text.len();
    for (count, (idx, _)) in text.char_indices().enumerate() {
        if count == max_chars {
            cutoff = idx;
            break;
        }
    }
    let slice = &text[..cutoff];
    slice
        .rfind(char::is_whitespace)
        .filter(|&pos| pos > 0)
        .map_or(slice, |pos| &slice[..pos])
        .trim_end()
}
