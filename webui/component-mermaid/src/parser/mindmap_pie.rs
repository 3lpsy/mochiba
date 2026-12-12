//! Mindmap and Pie chart parsers.

use crate::model::{
    MAX_MERMAID_NODES, MindmapDiagram, MindmapNode, PieDiagram, PieSlice, RenderError,
};
use crate::parser::dispatch::unquote;

pub(super) fn parse_mindmap(raw_source: &str) -> Result<MindmapDiagram, RenderError> {
    let mut nodes: Vec<MindmapNode> = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let mut saw_header = false;

    for raw in raw_source.lines() {
        let without_comment = raw.split("%%").next().unwrap_or("");
        let trimmed = without_comment.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !saw_header {
            if trimmed.starts_with("mindmap") {
                saw_header = true;
            }
            continue;
        }
        if nodes.len() >= MAX_MERMAID_NODES {
            return Err(RenderError::TooManyNodes);
        }
        let indent = without_comment
            .chars()
            .take_while(|c| c.is_whitespace())
            .map(|c| if c == '\t' { 2 } else { 1 })
            .sum::<usize>();
        let label = strip_mindmap_delimiters(trimmed);
        let idx = nodes.len();
        while stack.last().is_some_and(|&(lvl, _)| lvl >= indent) {
            stack.pop();
        }
        let depth = stack.len();
        nodes.push(MindmapNode {
            label,
            depth,
            children: Vec::new(),
        });
        if let Some(&(_, parent_idx)) = stack.last() {
            nodes[parent_idx].children.push(idx);
        }
        stack.push((indent, idx));
    }

    if nodes.is_empty() {
        return Err(RenderError::EmptyDiagram);
    }
    Ok(MindmapDiagram { nodes })
}

fn strip_mindmap_delimiters(raw: &str) -> String {
    let cleaned = raw.trim();
    for (open, close) in [
        ("root((", "))"),
        ("((", "))"),
        ("{{", "}}"),
        ("(", ")"),
        ("[", "]"),
    ] {
        if let Some(inner) = cleaned
            .strip_prefix(open)
            .and_then(|s| s.strip_suffix(close))
        {
            return unquote(inner);
        }
    }
    unquote(cleaned)
}

pub(super) fn parse_pie(header: &str, body: &[String]) -> Result<PieDiagram, RenderError> {
    let mut title = header
        .split_once("title ")
        .map(|(_, t)| unquote(t))
        .filter(|t| !t.is_empty());
    let mut slices = Vec::new();

    for line in body {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("title ") {
            title = Some(unquote(rest));
            continue;
        }
        if let Some((label_raw, value_raw)) = trimmed.split_once(':') {
            let label = unquote(label_raw);
            let value = value_raw.trim().parse::<f64>().unwrap_or(-1.0);
            if !label.is_empty() && value.is_finite() && value > 0.0 {
                if slices.len() >= MAX_MERMAID_NODES {
                    return Err(RenderError::TooManyNodes);
                }
                slices.push(PieSlice { label, value });
            }
        }
    }

    if slices.is_empty() {
        return Err(RenderError::EmptyDiagram);
    }
    Ok(PieDiagram { title, slices })
}
