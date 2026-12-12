//! Config and containerfile line tokenizers: Dockerfile, JSON, YAML, and TOML.

use super::keywords::is_keyword;
use super::tokenize::push_token;

pub(super) fn tokenize_dockerfile(line: &str) -> Vec<(&'static str, String)> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return vec![("syntax-comment", line.to_owned())];
    }
    let mut out = Vec::new();
    let indent_len = line.len() - trimmed.len();
    if indent_len > 0 {
        push_token(&mut out, "", &line[..indent_len]);
    }
    let mut chars = trimmed.chars().peekable();
    let mut is_first_word = true;
    while let Some(ch) = chars.next() {
        if ch == '#' {
            let mut comment = String::from("#");
            comment.extend(chars.by_ref());
            push_token(&mut out, "syntax-comment", &comment);
        } else if ch == '"' || ch == '\'' {
            let mut quoted = ch.to_string();
            let mut escaped = false;
            for next in chars.by_ref() {
                quoted.push(next);
                if next == ch && !escaped {
                    break;
                }
                escaped = next == '\\' && !escaped;
            }
            push_token(&mut out, "syntax-string", &quoted);
        } else if ch == '$' {
            let var = consume_shell_var(ch, &mut chars);
            push_token(&mut out, "syntax-type", &var);
        } else if ch.is_ascii_alphabetic() || ch == '_' {
            let mut word = ch.to_string();
            while chars
                .peek()
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
            {
                word.push(chars.next().unwrap_or_default());
            }
            let class = if (is_first_word || word.eq_ignore_ascii_case("AS"))
                && is_keyword("dockerfile", &word)
            {
                "syntax-keyword"
            } else {
                ""
            };
            is_first_word = false;
            push_token(&mut out, class, &word);
        } else {
            if !ch.is_whitespace() {
                is_first_word = false;
            }
            push_token(&mut out, "", &ch.to_string());
        }
    }
    out
}

pub(super) fn tokenize_json(line: &str) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '"' {
            let mut quoted = String::from("\"");
            let mut escaped = false;
            for next in chars.by_ref() {
                quoted.push(next);
                if next == '"' && !escaped {
                    break;
                }
                escaped = next == '\\' && !escaped;
            }
            let mut lookahead = chars.clone();
            let is_key = loop {
                match lookahead.next() {
                    Some(c) if c.is_whitespace() => {}
                    Some(':') => break true,
                    _ => break false,
                }
            };
            let class = if is_key {
                "syntax-type"
            } else {
                "syntax-string"
            };
            push_token(&mut out, class, &quoted);
        } else if ch.is_ascii_digit()
            || (ch == '-' && chars.peek().is_some_and(char::is_ascii_digit))
        {
            let mut num = ch.to_string();
            while chars
                .peek()
                .is_some_and(|c| c.is_ascii_digit() || matches!(*c, '.' | 'e' | 'E' | '+' | '-'))
            {
                num.push(chars.next().unwrap_or_default());
            }
            push_token(&mut out, "syntax-number", &num);
        } else if ch.is_ascii_alphabetic() {
            let mut word = ch.to_string();
            while chars.peek().is_some_and(char::is_ascii_alphabetic) {
                word.push(chars.next().unwrap_or_default());
            }
            let class = if is_keyword("json", &word) {
                "syntax-keyword"
            } else {
                ""
            };
            push_token(&mut out, class, &word);
        } else {
            push_token(&mut out, "", &ch.to_string());
        }
    }
    out
}

pub(super) fn tokenize_yaml(line: &str) -> Vec<(&'static str, String)> {
    let trimmed = line.trim();
    if trimmed == "---" || trimmed == "..." {
        return vec![("syntax-keyword", line.to_owned())];
    }
    if trimmed.starts_with('#') {
        return vec![("syntax-comment", line.to_owned())];
    }
    let mut out = Vec::new();
    if let Some((before_colon, after_colon)) = line.split_once(':')
        && !before_colon.contains('"')
        && !before_colon.contains('\'')
        && !before_colon.trim().is_empty()
    {
        let prefix_len = before_colon.len() - before_colon.trim_start().len();
        if prefix_len > 0 {
            push_token(&mut out, "", &before_colon[..prefix_len]);
        }
        let key_part = &before_colon[prefix_len..];
        if let Some(rest) = key_part.strip_prefix("- ") {
            push_token(&mut out, "syntax-keyword", "- ");
            push_token(&mut out, "syntax-type", rest);
        } else {
            push_token(&mut out, "syntax-type", key_part);
        }
        push_token(&mut out, "", ":");
        tokenize_config_value(after_colon, &mut out);
        return out;
    }
    tokenize_config_value(line, &mut out);
    out
}

pub(super) fn tokenize_toml(line: &str) -> Vec<(&'static str, String)> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return vec![("syntax-comment", line.to_owned())];
    }
    if trimmed.starts_with('[') {
        return vec![("syntax-keyword", line.to_owned())];
    }
    let mut out = Vec::new();
    if let Some((key_side, val_side)) = line.split_once('=')
        && !key_side.contains('#')
    {
        push_token(&mut out, "syntax-type", key_side);
        push_token(&mut out, "", "=");
        tokenize_config_value(val_side, &mut out);
        return out;
    }
    tokenize_config_value(line, &mut out);
    out
}

fn tokenize_config_value(text: &str, out: &mut Vec<(&'static str, String)>) {
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '#' {
            let mut comment = String::from("#");
            comment.extend(chars.by_ref());
            push_token(out, "syntax-comment", &comment);
        } else if ch == '"' || ch == '\'' {
            let mut quoted = ch.to_string();
            let mut escaped = false;
            for next in chars.by_ref() {
                quoted.push(next);
                if next == ch && !escaped {
                    break;
                }
                escaped = next == '\\' && !escaped;
            }
            push_token(out, "syntax-string", &quoted);
        } else if ch.is_ascii_digit() {
            let mut num = ch.to_string();
            while chars
                .peek()
                .is_some_and(|c| c.is_ascii_digit() || matches!(*c, '.' | '_'))
            {
                num.push(chars.next().unwrap_or_default());
            }
            push_token(out, "syntax-number", &num);
        } else if ch.is_ascii_alphabetic() {
            let mut word = ch.to_string();
            while chars
                .peek()
                .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(*c, '_' | '-'))
            {
                word.push(chars.next().unwrap_or_default());
            }
            let class = if is_keyword("yaml", &word) {
                "syntax-keyword"
            } else {
                ""
            };
            push_token(out, class, &word);
        } else {
            push_token(out, "", &ch.to_string());
        }
    }
}

pub(super) fn consume_shell_var(
    first: char,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> String {
    let mut var = first.to_string();
    if chars.peek() == Some(&'{') {
        for next in chars.by_ref() {
            var.push(next);
            if next == '}' {
                break;
            }
        }
    } else {
        while chars
            .peek()
            .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
        {
            var.push(chars.next().unwrap_or_default());
        }
    }
    var
}
