//! Markup and stylesheet line tokenizers: Diff, Markdown, HTML, and CSS.

use super::keywords::is_keyword;
use super::tokenize::push_token;

pub(super) fn tokenize_diff(line: &str) -> Vec<(&'static str, String)> {
    let class = if line.starts_with("@@") {
        "syntax-keyword"
    } else if line.starts_with('+') && !line.starts_with("+++") {
        "syntax-diff-add"
    } else if line.starts_with('-') && !line.starts_with("---") {
        "syntax-diff-del"
    } else if line.starts_with("diff ") || line.starts_with("+++") || line.starts_with("---") {
        "syntax-comment"
    } else {
        ""
    };
    vec![(class, line.to_owned())]
}

pub(super) fn tokenize_markdown(line: &str) -> Vec<(&'static str, String)> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return vec![("syntax-keyword", line.to_owned())];
    }
    if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
        return vec![("syntax-type", line.to_owned())];
    }
    if trimmed.starts_with('>') {
        return vec![("syntax-comment", line.to_owned())];
    }
    let mut out = Vec::new();
    let indent_len = line.len() - trimmed.len();
    if indent_len > 0 {
        push_token(&mut out, "", &line[..indent_len]);
    }
    let rest = if let Some(after) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))
    {
        push_token(&mut out, "syntax-keyword", &trimmed[..2]);
        after
    } else {
        trimmed
    };
    let mut chars = rest.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '`' {
            let mut code = String::from("`");
            for next in chars.by_ref() {
                code.push(next);
                if next == '`' {
                    break;
                }
            }
            push_token(&mut out, "syntax-string", &code);
        } else if ch == '*' && chars.peek() == Some(&'*') {
            let mut bold = String::from("**");
            chars.next();
            while let Some(next) = chars.next() {
                bold.push(next);
                if next == '*' && chars.peek() == Some(&'*') {
                    bold.push(chars.next().unwrap_or_default());
                    break;
                }
            }
            push_token(&mut out, "syntax-type", &bold);
        } else {
            push_token(&mut out, "", &ch.to_string());
        }
    }
    out
}

pub(super) fn tokenize_html(line: &str) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let mut rest = line;
    while !rest.is_empty() {
        if rest.starts_with("<!--") {
            let end = rest.find("-->").map_or(rest.len(), |i| i + 3);
            push_token(&mut out, "syntax-comment", &rest[..end]);
            rest = &rest[end..];
        } else if rest.starts_with('<') {
            let end = rest.find('>').map_or(rest.len(), |i| i + 1);
            tokenize_html_tag(&rest[..end], &mut out);
            rest = &rest[end..];
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            push_token(&mut out, "", &rest[..end]);
            rest = &rest[end..];
        }
    }
    out
}

fn tokenize_html_tag(tag: &str, out: &mut Vec<(&'static str, String)>) {
    let mut chars = tag.chars().peekable();
    let mut seen_name = false;
    while let Some(ch) = chars.next() {
        if ch == '<' || ch == '>' || ch == '/' || ch == '=' {
            push_token(out, "syntax-keyword", &ch.to_string());
        } else if ch == '"' || ch == '\'' {
            let mut val = ch.to_string();
            for next in chars.by_ref() {
                val.push(next);
                if next == ch {
                    break;
                }
            }
            push_token(out, "syntax-string", &val);
        } else if ch.is_ascii_alphabetic() || ch == '_' {
            let mut ident = ch.to_string();
            while chars
                .peek()
                .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(*c, '-' | '_' | ':'))
            {
                ident.push(chars.next().unwrap_or_default());
            }
            let class = if seen_name {
                "syntax-type"
            } else {
                seen_name = true;
                "syntax-keyword"
            };
            push_token(out, class, &ident);
        } else {
            push_token(out, "", &ch.to_string());
        }
    }
}

pub(super) fn tokenize_css(line: &str) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '/' && chars.peek() == Some(&'*') {
            let mut comment = String::from("/*");
            chars.next();
            while let Some(next) = chars.next() {
                comment.push(next);
                if next == '*' && chars.peek() == Some(&'/') {
                    comment.push(chars.next().unwrap_or_default());
                    break;
                }
            }
            push_token(&mut out, "syntax-comment", &comment);
        } else if ch == '@' {
            let mut rule = String::from("@");
            while chars
                .peek()
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '-')
            {
                rule.push(chars.next().unwrap_or_default());
            }
            push_token(&mut out, "syntax-keyword", &rule);
        } else if ch == '#' && chars.peek().is_some_and(char::is_ascii_hexdigit) {
            let mut hex = String::from("#");
            while chars.peek().is_some_and(char::is_ascii_hexdigit) {
                hex.push(chars.next().unwrap_or_default());
            }
            push_token(&mut out, "syntax-number", &hex);
        } else if ch == '"' || ch == '\'' {
            let mut quoted = ch.to_string();
            for next in chars.by_ref() {
                quoted.push(next);
                if next == ch {
                    break;
                }
            }
            push_token(&mut out, "syntax-string", &quoted);
        } else if ch.is_ascii_digit() {
            let mut num = ch.to_string();
            while chars
                .peek()
                .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(*c, '.' | '%'))
            {
                num.push(chars.next().unwrap_or_default());
            }
            push_token(&mut out, "syntax-number", &num);
        } else if ch.is_ascii_alphabetic() || ch == '-' {
            let mut ident = ch.to_string();
            while chars
                .peek()
                .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(*c, '-' | '_'))
            {
                ident.push(chars.next().unwrap_or_default());
            }
            let is_prop = chars.peek() == Some(&':');
            let class = if is_prop {
                "syntax-type"
            } else if is_keyword("css", &ident) {
                "syntax-keyword"
            } else {
                ""
            };
            push_token(&mut out, class, &ident);
        } else {
            push_token(&mut out, "", &ch.to_string());
        }
    }
    out
}
