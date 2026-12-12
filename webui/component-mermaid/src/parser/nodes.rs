//! Flowchart node token and identifier parsing helpers.

use crate::model::NodeShape;
use crate::parser::dispatch::unquote;

pub(super) fn parse_node_token(raw: &str) -> (String, Option<String>, Option<NodeShape>) {
    let trimmed = raw.trim().split(":::").next().unwrap_or("").trim();
    if trimmed.is_empty() {
        return (String::new(), None, None);
    }
    let Some(split_at) = trimmed.find(['[', '(', '{']) else {
        let id = sanitize_id(trimmed);
        return (id, None, None);
    };
    let id = sanitize_id(&trimmed[..split_at]);
    let rest = &trimmed[split_at..];
    let shapes: &[(&str, &str, NodeShape)] = &[
        ("([", "])", NodeShape::Stadium),
        ("((", "))", NodeShape::Circle),
        ("{{", "}}", NodeShape::Hexagon),
        ("[[", "]]", NodeShape::Subroutine),
        ("[(", ")]", NodeShape::Cylinder),
        ("[", "]", NodeShape::Rect),
        ("(", ")", NodeShape::Rounded),
        ("{", "}", NodeShape::Diamond),
    ];
    for &(open, close, shape) in shapes {
        if let Some(inner) = rest.strip_prefix(open).and_then(|s| s.strip_suffix(close)) {
            return (id, Some(unquote(inner)), Some(shape));
        }
    }
    (id, None, None)
}

fn sanitize_id(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|ch| {
            ch.is_alphanumeric()
                || matches!(ch, '_' | '-' | '.')
                || (!ch.is_ascii() && !ch.is_whitespace() && !ch.is_control())
        })
        .collect()
}
