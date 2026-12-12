use super::inline::clean_inline;

pub(super) fn parse_fence(line: &str) -> Option<(char, usize)> {
    let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let rest = &line[leading_spaces..];
    let first = rest.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = rest.chars().take_while(|&c| c == first).count();
    (count >= 3).then_some((first, count))
}

pub(super) fn is_closing_fence(line: &str, fence_ch: char, min_len: usize) -> bool {
    let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
    if leading_spaces > 3 {
        return false;
    }
    let rest = &line[leading_spaces..];
    let count = rest.chars().take_while(|&c| c == fence_ch).count();
    count >= min_len && rest[count * fence_ch.len_utf8()..].trim().is_empty()
}

pub(super) fn is_table_divider(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.contains('-')
        && trimmed.contains('|')
        && trimmed
            .bytes()
            .all(|b| matches!(b, b'|' | b'-' | b':' | b' ' | b'\t'))
}

pub(super) fn speak_table_row(row: &str) -> String {
    let cells: Vec<String> = row
        .trim()
        .trim_matches('|')
        .split('|')
        .map(clean_inline)
        .filter(|cell| !cell.is_empty())
        .collect();
    if cells.is_empty() {
        String::new()
    } else {
        ensure_terminal_pause(&cells.join(", "))
    }
}

pub(super) fn is_horizontal_rule(trimmed: &str) -> bool {
    let compact: Vec<u8> = trimmed
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    compact.len() >= 3
        && matches!(compact[0], b'-' | b'*' | b'_')
        && compact.iter().all(|&b| b == compact[0])
}

pub(super) fn strip_blockquotes(mut line: &str) -> &str {
    loop {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix('>') {
            line = rest.trim_start();
        } else {
            return trimmed;
        }
    }
}

pub(super) fn strip_heading(line: &str) -> Option<&str> {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &line[hashes..];
    if !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    Some(rest.trim().trim_end_matches('#').trim())
}

pub(super) fn strip_list_marker(line: &str) -> &str {
    let after_bullet = line
        .strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("+ "))
        .or_else(|| strip_ordered_marker(line))
        .unwrap_or(line);
    after_bullet
        .strip_prefix("[ ] ")
        .or_else(|| after_bullet.strip_prefix("[x] "))
        .or_else(|| after_bullet.strip_prefix("[X] "))
        .unwrap_or(after_bullet)
}

fn strip_ordered_marker(line: &str) -> Option<&str> {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let rest = &line[digits..];
    rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") "))
}

pub(super) fn ensure_terminal_pause(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.ends_with(['.', '!', '?', ':', ';', '…']) {
        trimmed.to_owned()
    } else {
        format!("{trimmed}.")
    }
}

pub(super) fn collapse_spaces(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_space = false;
    for ch in input.chars() {
        if ch.is_whitespace() {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim().to_owned()
}
