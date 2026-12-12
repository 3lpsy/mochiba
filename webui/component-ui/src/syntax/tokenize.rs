//! Core line tokenizer dispatching structured formats and programming languages.

use super::config::{
    consume_shell_var, tokenize_dockerfile, tokenize_json, tokenize_toml, tokenize_yaml,
};
use super::keywords::{is_keyword, is_type_token};
use super::markup::{tokenize_css, tokenize_diff, tokenize_html, tokenize_markdown};

/// Splits one source line using generic multi-language heuristics.
pub fn tokens(line: &str) -> Vec<(&'static str, String)> {
    tokens_for_language("", line)
}

/// Splits one source line into syntax-highlight spans tailored to `lang`.
#[allow(clippy::too_many_lines)]
pub fn tokens_for_language(lang: &str, line: &str) -> Vec<(&'static str, String)> {
    let norm = normalize_lang(lang);
    match norm {
        "diff" => return tokenize_diff(line),
        "html" => return tokenize_html(line),
        "markdown" => return tokenize_markdown(line),
        "dockerfile" => return tokenize_dockerfile(line),
        "json" => return tokenize_json(line),
        "yaml" => return tokenize_yaml(line),
        "toml" => return tokenize_toml(line),
        "css" => return tokenize_css(line),
        _ => {}
    }

    if norm == "cpp" && line.trim_start().starts_with('#') {
        return tokenize_cpp_directive(line);
    }

    let hash_comments = matches!(norm, "" | "python" | "sh");
    let slash_comments = matches!(norm, "" | "rust" | "ts" | "js" | "go" | "cpp");
    let sql_comments = norm == "sql";

    let mut result: Vec<(&'static str, String)> = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        let mut word = ch.to_string();
        let class = if ch == '#'
            && norm == "rust"
            && (chars.peek() == Some(&'[') || chars.peek() == Some(&'!'))
        {
            for next in chars.by_ref() {
                word.push(next);
                if next == ']' {
                    break;
                }
            }
            "syntax-type"
        } else if ch == '@' && matches!(norm, "python" | "ts") {
            while chars
                .peek()
                .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(*c, '_' | '.'))
            {
                word.push(chars.next().unwrap_or_default());
            }
            "syntax-type"
        } else if ch == '$' && norm == "sh" {
            word = consume_shell_var(ch, &mut chars);
            "syntax-type"
        } else if ch == '\'' && norm == "rust" && is_rust_lifetime(&chars) {
            while chars
                .peek()
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
            {
                word.push(chars.next().unwrap_or_default());
            }
            "syntax-type"
        } else if ch == '"'
            || ch == '\''
            || (ch == '`' && matches!(norm, "ts" | "js" | "sh" | "go"))
        {
            let mut escaped = false;
            for next in chars.by_ref() {
                word.push(next);
                if next == ch && !escaped {
                    break;
                }
                escaped = next == '\\' && !escaped;
            }
            "syntax-string"
        } else if (hash_comments && ch == '#')
            || (slash_comments && ch == '/' && chars.peek() == Some(&'/'))
            || (sql_comments && ch == '-' && chars.peek() == Some(&'-'))
        {
            word.extend(chars.by_ref());
            "syntax-comment"
        } else if ch == '/' && chars.peek() == Some(&'*') && slash_comments {
            word.push(chars.next().unwrap_or_default());
            while let Some(next) = chars.next() {
                word.push(next);
                if next == '*' && chars.peek() == Some(&'/') {
                    word.push(chars.next().unwrap_or_default());
                    break;
                }
            }
            "syntax-comment"
        } else if ch.is_ascii_alphabetic() || ch == '_' {
            while chars
                .peek()
                .is_some_and(|c| c.is_alphanumeric() || *c == '_')
            {
                word.push(chars.next().unwrap_or_default());
            }
            if norm == "rust" && chars.peek() == Some(&'!') {
                word.push(chars.next().unwrap_or_default());
                "syntax-type"
            } else if is_keyword(norm, &word) {
                "syntax-keyword"
            } else if is_type_token(norm, &word) {
                "syntax-type"
            } else {
                ""
            }
        } else if ch.is_ascii_digit() {
            while chars
                .peek()
                .is_some_and(|c| c.is_ascii_hexdigit() || matches!(*c, '.' | '_' | 'x' | 'X'))
            {
                word.push(chars.next().unwrap_or_default());
            }
            "syntax-number"
        } else {
            ""
        };
        push_token(&mut result, class, &word);
    }
    result
}

fn is_rust_lifetime(chars: &std::iter::Peekable<std::str::Chars<'_>>) -> bool {
    let mut lookahead = chars.clone();
    let Some(first) = lookahead.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    lookahead.next() != Some('\'')
}

fn tokenize_cpp_directive(line: &str) -> Vec<(&'static str, String)> {
    let trimmed = line.trim_start();
    let indent_len = line.len() - trimmed.len();
    let mut out = Vec::new();
    if indent_len > 0 {
        push_token(&mut out, "", &line[..indent_len]);
    }
    let split = trimmed
        .find(|c: char| c.is_whitespace())
        .unwrap_or(trimmed.len());
    push_token(&mut out, "syntax-keyword", &trimmed[..split]);
    if split < trimmed.len() {
        push_token(&mut out, "syntax-string", &trimmed[split..]);
    }
    out
}

fn normalize_lang(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "rs" | "rust" => "rust",
        "ts" | "tsx" | "typescript" => "ts",
        "js" | "jsx" | "mjs" | "cjs" | "javascript" => "js",
        "py" | "python" => "python",
        "go" | "golang" => "go",
        "sh" | "bash" | "zsh" | "shell" => "sh",
        "json" | "jsonl" => "json",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "sql" => "sql",
        "html" | "htm" | "xml" => "html",
        "css" | "scss" => "css",
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" => "cpp",
        "diff" | "patch" => "diff",
        "md" | "markdown" | "mdx" => "markdown",
        "dockerfile" => "dockerfile",
        _ => "",
    }
}

pub(super) fn push_token(out: &mut Vec<(&'static str, String)>, class: &'static str, word: &str) {
    if class.is_empty()
        && let Some(("", previous)) = out.last_mut()
    {
        previous.push_str(word);
    } else {
        out.push((class, word.to_owned()));
    }
}
