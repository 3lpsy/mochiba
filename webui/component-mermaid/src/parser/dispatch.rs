//! Diagram type dispatcher and line sanitizer.

use crate::model::{Diagram, MAX_MERMAID_SOURCE_BYTES, RenderError};

/// Parses Mermaid source into a bounded AST, rejecting oversized or unsupported diagrams.
pub fn parse_diagram(source: &str) -> Result<Diagram, RenderError> {
    if source.len() > MAX_MERMAID_SOURCE_BYTES {
        return Err(RenderError::SourceTooLarge);
    }
    let lines = preprocess(source);
    let Some((header, body)) = lines.split_first() else {
        return Err(RenderError::EmptyDiagram);
    };
    let trimmed = header.trim();
    let first_word = trimmed.split_whitespace().next().unwrap_or("");
    match first_word {
        "flowchart" | "graph" => super::flowchart::parse(trimmed, body).map(Diagram::Flowchart),
        "sequenceDiagram" => super::sequence::parse(body).map(Diagram::Sequence),
        "stateDiagram" | "stateDiagram-v2" => super::state::parse(body).map(Diagram::State),
        "classDiagram" => super::class_er::parse_class(body).map(Diagram::Class),
        "erDiagram" => super::class_er::parse_er(body).map(Diagram::Er),
        "mindmap" => super::mindmap_pie::parse_mindmap(source).map(Diagram::Mindmap),
        "pie" => super::mindmap_pie::parse_pie(trimmed, body).map(Diagram::Pie),
        other => Err(RenderError::UnsupportedType(other.to_owned())),
    }
}

/// Strips Mermaid comments, init directives, and interactive click/link directives.
fn preprocess(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in source.lines() {
        let without_comment = raw.split("%%").next().unwrap_or("");
        let trimmed = without_comment.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("click ")
            || lower.starts_with("linkstyle ")
            || lower.starts_with("classdef ")
            || lower.starts_with("style ")
        {
            continue;
        }
        out.push(trimmed.to_owned());
    }
    out
}

/// Trims matching surrounding double or single quotes from a parsed label.
pub(super) fn unquote(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        return trimmed[1..trimmed.len() - 1]
            .replace("<br/>", " ")
            .replace("<br>", " ");
    }
    trimmed.replace("<br/>", " ").replace("<br>", " ")
}
