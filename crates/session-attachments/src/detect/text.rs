//! UTF-8 text, SVG, HTML, JSON, CSV, Markdown, and source-code attachment classification.

use gatehouse_wire::AttachmentKind;

use super::magic::{DetectedMedia, plain};

pub(super) fn is_valid_utf8_text_prefix(prefix: &[u8]) -> bool {
    let valid_end = match std::str::from_utf8(prefix) {
        Ok(_) => prefix.len(),
        Err(err) if err.error_len().is_none() => err.valid_up_to(),
        Err(_) => return false,
    };
    let text = std::str::from_utf8(&prefix[..valid_end]).unwrap_or("");
    !text
        .chars()
        .any(|c| c == '\0' || (c.is_control() && !matches!(c, '\n' | '\r' | '\t' | '\x0C')))
}

pub(super) fn classify_text(ext: &str, filename: &str, prefix: &[u8]) -> DetectedMedia {
    let valid_end = std::str::from_utf8(prefix).map_or_else(|e| e.valid_up_to(), str::len);
    let head = std::str::from_utf8(&prefix[..valid_end])
        .unwrap_or("")
        .trim_start_matches('\u{FEFF}')
        .trim_start();
    let head_lower = head.to_ascii_lowercase();

    if ext == "svg"
        || head_lower.starts_with("<svg")
        || (head_lower.starts_with("<?xml") && head_lower.contains("<svg"))
    {
        return plain("image/svg+xml", AttachmentKind::Svg);
    }
    if matches!(ext, "html" | "htm")
        || head_lower.starts_with("<!doctype html")
        || head_lower.starts_with("<html")
    {
        return plain("text/html", AttachmentKind::Html);
    }
    if ext == "json" {
        return plain("application/json", AttachmentKind::Json);
    }
    if ext == "csv" {
        return plain("text/csv", AttachmentKind::Csv);
    }
    if ext == "tsv" {
        return plain("text/tab-separated-values", AttachmentKind::Csv);
    }
    if matches!(ext, "md" | "markdown") {
        return plain("text/markdown", AttachmentKind::Markdown);
    }
    if is_code_file(ext, filename) {
        return plain("text/plain", AttachmentKind::Code);
    }
    plain("text/plain", AttachmentKind::Text)
}

fn is_code_file(ext: &str, filename: &str) -> bool {
    matches!(
        ext,
        "rs" | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "mjs"
            | "cjs"
            | "py"
            | "go"
            | "sh"
            | "bash"
            | "zsh"
            | "toml"
            | "yaml"
            | "yml"
            | "sql"
            | "css"
            | "scss"
            | "c"
            | "h"
            | "cc"
            | "cpp"
            | "hpp"
            | "java"
            | "kt"
            | "swift"
            | "rb"
            | "php"
            | "xml"
            | "diff"
            | "patch"
            | "proto"
            | "just"
    ) || matches!(
        filename.to_ascii_lowercase().as_str(),
        "dockerfile" | "makefile" | "justfile" | "cargo.lock"
    )
}
