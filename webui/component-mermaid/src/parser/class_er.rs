//! Class diagram and Entity-Relationship (ER) diagram parsers.

use crate::model::{Direction, EdgeStyle, FlowGraph, GraphEdge, NodeShape, RenderError};
use crate::parser::dispatch::unquote;

pub(super) fn parse_class(body: &[String]) -> Result<FlowGraph, RenderError> {
    let mut graph = FlowGraph {
        direction: Direction::TopDown,
        nodes: Vec::new(),
        edges: Vec::new(),
        subgraphs: Vec::new(),
    };
    let mut active_class: Option<String> = None;

    for line in body {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(current) = &active_class {
            if trimmed == "}" {
                active_class = None;
            } else if let Some(node) = graph.nodes.iter_mut().find(|n| n.id == *current)
                && node.lines.len() < 12
            {
                node.lines.push(trimmed.to_owned());
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("class ") {
            let clean = rest.trim_end_matches('{').trim();
            let id = clean.split_whitespace().next().unwrap_or("");
            if !id.is_empty() {
                graph.ensure_node(id, Some(id.to_owned()), Some(NodeShape::Rect), None)?;
                if trimmed.ends_with('{') {
                    active_class = Some(id.to_owned());
                }
            }
            continue;
        }
        if let Some((from, to, style, label)) = parse_class_relation(trimmed) {
            graph.ensure_node(&from, None, Some(NodeShape::Rect), None)?;
            graph.ensure_node(&to, None, Some(NodeShape::Rect), None)?;
            graph.push_edge(GraphEdge {
                from,
                to,
                label,
                style,
                has_arrow: true,
                start_marker: None,
                end_marker: None,
            })?;
            continue;
        }
        if let Some((class_name, member)) = trimmed.split_once(':') {
            let id = class_name.trim();
            if !id.is_empty() && !id.contains(' ') {
                graph.ensure_node(id, None, Some(NodeShape::Rect), None)?;
                if let Some(node) = graph.nodes.iter_mut().find(|n| n.id == id)
                    && node.lines.len() < 12
                {
                    node.lines.push(member.trim().to_owned());
                }
            }
        }
    }

    if graph.nodes.is_empty() {
        return Err(RenderError::EmptyDiagram);
    }
    Ok(graph)
}

fn parse_class_relation(line: &str) -> Option<(String, String, EdgeStyle, Option<String>)> {
    const RELS: &[(&str, EdgeStyle)] = &[
        ("<|--", EdgeStyle::Solid),
        ("--|>", EdgeStyle::Solid),
        ("*--", EdgeStyle::Solid),
        ("o--", EdgeStyle::Solid),
        ("..|>", EdgeStyle::Dashed),
        ("<|..", EdgeStyle::Dashed),
        ("..>", EdgeStyle::Dashed),
        ("-->", EdgeStyle::Solid),
        ("--", EdgeStyle::Solid),
    ];
    let (body, label) = match line.split_once(':') {
        Some((lhs, rhs)) => (lhs.trim(), Some(unquote(rhs))),
        None => (line, None),
    };
    for &(rel, style) in RELS {
        if let Some((left, right)) = body.split_once(rel) {
            let from = left.split_whitespace().next()?.trim_matches('"').to_owned();
            let to = right
                .split_whitespace()
                .last()?
                .trim_matches('"')
                .to_owned();
            if !from.is_empty() && !to.is_empty() {
                return Some((from, to, style, label.filter(|l| !l.is_empty())));
            }
        }
    }
    None
}

pub(super) fn parse_er(body: &[String]) -> Result<FlowGraph, RenderError> {
    let mut graph = FlowGraph {
        direction: Direction::LeftRight,
        nodes: Vec::new(),
        edges: Vec::new(),
        subgraphs: Vec::new(),
    };
    let mut active_entity: Option<String> = None;

    for line in body {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(current) = &active_entity {
            if trimmed == "}" {
                active_entity = None;
            } else if let Some(node) = graph.nodes.iter_mut().find(|n| n.id == *current)
                && node.lines.len() < 12
            {
                node.lines.push(trimmed.to_owned());
            }
            continue;
        }
        if trimmed.ends_with('{') && !trimmed.contains("--") && !trimmed.contains("..") {
            let id = trimmed.trim_end_matches('{').trim();
            if !id.is_empty() {
                graph.ensure_node(id, Some(id.to_owned()), Some(NodeShape::Rect), None)?;
                active_entity = Some(id.to_owned());
            }
            continue;
        }
        if let Some(edge) = parse_er_relation(trimmed) {
            graph.ensure_node(&edge.from, None, Some(NodeShape::Rect), None)?;
            graph.ensure_node(&edge.to, None, Some(NodeShape::Rect), None)?;
            graph.push_edge(edge)?;
        }
    }

    if graph.nodes.is_empty() {
        return Err(RenderError::EmptyDiagram);
    }
    Ok(graph)
}

fn parse_er_relation(line: &str) -> Option<GraphEdge> {
    let (rel_part, label_part) = line.split_once(':')?;
    let tokens: Vec<&str> = rel_part.split_whitespace().collect();
    if tokens.len() < 3 {
        return None;
    }
    let from = tokens[0].trim_matches('"').to_owned();
    let connector = tokens[1];
    let to = tokens[2].trim_matches('"').to_owned();
    let (left_card, style, right_card) = if let Some((l, r)) = connector.split_once("--") {
        (l, EdgeStyle::Solid, r)
    } else if let Some((l, r)) = connector.split_once("..") {
        (l, EdgeStyle::Dashed, r)
    } else {
        return None;
    };
    let label = unquote(label_part);
    Some(GraphEdge {
        from,
        to,
        label: (!label.is_empty()).then_some(label),
        style,
        has_arrow: false,
        start_marker: Some(left_card.to_owned()),
        end_marker: Some(right_card.to_owned()),
    })
}
