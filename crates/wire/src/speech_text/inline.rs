use super::blocks::collapse_spaces;

/// Cleans inline markdown, URLs, HTML tags, and emphasis into plain spoken text.
pub(super) fn clean_inline(line: &str) -> String {
    let step = strip_images_and_links(line);
    let step = strip_html_tags(&step);
    let step = unwrap_inline_code(&step);
    let step = strip_bare_urls(&step);
    let step = strip_emphasis(&step);
    collapse_spaces(&step)
}

fn strip_images_and_links(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut has_close_bracket = true;
    let mut has_close_paren = true;
    while i < bytes.len() {
        let is_image = bytes[i] == b'!' && bytes.get(i + 1) == Some(&b'[');
        let bracket_start = if is_image { i + 1 } else { i };
        if has_close_bracket
            && has_close_paren
            && (is_image || bytes[i] == b'[')
            && let Some((label, next)) = parse_link_at(
                input,
                bracket_start,
                &mut has_close_bracket,
                &mut has_close_paren,
            )
        {
            out.push_str(label);
            i = next;
            continue;
        }
        let ch = input[i..].chars().next().unwrap_or_default();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn parse_link_at<'a>(
    input: &'a str,
    open_bracket: usize,
    has_close_bracket: &mut bool,
    has_close_paren: &mut bool,
) -> Option<(&'a str, usize)> {
    let after_open = open_bracket + 1;
    let Some(rel_close) = input[after_open..].find(']') else {
        *has_close_bracket = false;
        return None;
    };
    let close_bracket = after_open + rel_close;
    let open_paren = close_bracket + 1;
    if input.as_bytes().get(open_paren) != Some(&b'(') {
        return None;
    }
    let mut depth = 0usize;
    let mut idx = open_paren;
    while idx < input.len() {
        match input.as_bytes()[idx] {
            b'(' => depth += 1,
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some((&input[after_open..close_bracket], idx + 1));
                }
            }
            b'\n' => return None,
            _ => {}
        }
        idx += 1;
    }
    *has_close_paren = false;
    None
}

fn strip_html_tags(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut has_gt = true;
    while i < bytes.len() {
        if has_gt
            && bytes[i] == b'<'
            && bytes
                .get(i + 1)
                .is_some_and(|b| b.is_ascii_alphabetic() || matches!(b, b'/' | b'!'))
        {
            if let Some(rel_end) = input[i + 1..].find('>') {
                i = i + 1 + rel_end + 1;
                continue;
            }
            has_gt = false;
        }
        let ch = input[i..].chars().next().unwrap_or_default();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn unwrap_inline_code(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut absent_small_runs = 0u8;
    let mut max_run_remaining = usize::MAX;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let tick_len = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            let rest = &input[i + tick_len..];
            let is_known_absent = tick_len > max_run_remaining
                || (tick_len <= 8 && (absent_small_runs & (1u8 << (tick_len - 1))) != 0);
            if !is_known_absent && rest.len() >= tick_len {
                match find_backtick_run(rest.as_bytes(), tick_len) {
                    Ok(end) => {
                        out.push_str(rest[..end].trim());
                        i += tick_len + end + tick_len;
                        continue;
                    }
                    Err(longest_seen) => {
                        max_run_remaining = max_run_remaining.min(longest_seen);
                        if tick_len <= 8 {
                            absent_small_runs |= 1u8 << (tick_len - 1);
                        }
                    }
                }
            }
            out.push_str(&input[i..i + tick_len]);
            i += tick_len;
            continue;
        }
        let ch = input[i..].chars().next().unwrap_or_default();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn find_backtick_run(haystack: &[u8], run_len: usize) -> Result<usize, usize> {
    let mut pos = 0;
    let mut longest = 0;
    while pos < haystack.len() {
        if haystack[pos] == b'`' {
            let len = haystack[pos..].iter().take_while(|&&b| b == b'`').count();
            if len == run_len {
                return Ok(pos);
            }
            longest = longest.max(len);
            pos += len;
        } else {
            pos += 1;
        }
    }
    Err(longest)
}

fn strip_bare_urls(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let rest = &input[i..];
        if rest.starts_with("https://")
            || rest.starts_with("http://")
            || rest.starts_with("file://")
        {
            let mut end = rest
                .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\''))
                .unwrap_or(rest.len());
            while let Some(last) = rest[..end].chars().next_back()
                && matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']')
            {
                end -= last.len_utf8();
            }
            i += end;
            continue;
        }
        let ch = rest.chars().next().unwrap_or_default();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strip_emphasis(input: &str) -> String {
    let step = strip_delimited(input, "**", false);
    let step = strip_delimited(&step, "~~", false);
    let step = strip_delimited(&step, "__", true);
    let step = strip_delimited(&step, "*", false);
    strip_delimited(&step, "_", true)
}

fn strip_delimited(input: &str, delim: &str, require_word_boundary: bool) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let dlen = delim.len();
    while i < input.len() {
        let rest = &input[i..];
        let prev = input[..i].chars().next_back();
        if rest.starts_with(delim)
            && (!require_word_boundary || !prev.is_some_and(char::is_alphanumeric))
            && let Some(inner_rest) = rest.get(dlen..)
            && let Some(first_inner) = inner_rest.chars().next()
            && !first_inner.is_whitespace()
        {
            if let Some(end) = find_closing_delim(inner_rest, delim, require_word_boundary) {
                out.push_str(&inner_rest[..end]);
                i += dlen + end + dlen;
                continue;
            }
            out.push_str(rest);
            break;
        }
        let ch = rest.chars().next().unwrap_or_default();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn find_closing_delim(inner: &str, delim: &str, require_word_boundary: bool) -> Option<usize> {
    let dlen = delim.len();
    let mut offset = 0;
    while let Some(rel) = inner[offset..].find(delim) {
        let pos = offset + rel;
        let before = inner[..pos].chars().next_back();
        let after = inner[pos + dlen..].chars().next();
        let is_valid_before = before.is_some_and(|c| !c.is_whitespace());
        let is_valid_after = !require_word_boundary || !after.is_some_and(char::is_alphanumeric);
        if pos > 0 && is_valid_before && is_valid_after {
            return Some(pos);
        }
        offset = pos + dlen;
    }
    None
}
