//! State diagram (`stateDiagram` / `stateDiagram-v2`) parser.

use crate::model::{Direction, EdgeStyle, FlowGraph, GraphEdge, NodeShape, RenderError};
use crate::parser::dispatch::unquote;

pub(super) fn parse(body: &[String]) -> Result<FlowGraph, RenderError> {
    let mut graph = FlowGraph {
        direction: Direction::TopDown,
        nodes: Vec::new(),
        edges: Vec::new(),
        subgraphs: Vec::new(),
    };
    let mut start_counter = 0_usize;
    let mut end_counter = 0_usize;

    for line in body {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("note ") || trimmed == "end note" {
            continue;
        }
        if let Some(dir) = trimmed.strip_prefix("direction ") {
            graph.direction = match dir.trim() {
                "LR" => Direction::LeftRight,
                "RL" => Direction::RightLeft,
                "BT" => Direction::BottomTop,
                _ => Direction::TopDown,
            };
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("state ")
            && let Some((desc, id)) = rest.split_once(" as ")
        {
            let clean_id = id.trim();
            if !clean_id.is_empty() {
                graph.ensure_node(
                    clean_id,
                    Some(unquote(desc)),
                    Some(NodeShape::Rounded),
                    None,
                )?;
            }
            continue;
        }
        if let Some((from_raw, rest)) = trimmed.split_once("-->") {
            let (to_raw, label_raw) = rest.split_once(':').unwrap_or((rest, ""));
            let from_id = resolve_state_node(
                &mut graph,
                from_raw.trim(),
                true,
                &mut start_counter,
                &mut end_counter,
            )?;
            let to_id = resolve_state_node(
                &mut graph,
                to_raw.trim(),
                false,
                &mut start_counter,
                &mut end_counter,
            )?;
            let label = unquote(label_raw);
            graph.push_edge(GraphEdge {
                from: from_id,
                to: to_id,
                label: (!label.is_empty()).then_some(label),
                style: EdgeStyle::Solid,
                has_arrow: true,
                start_marker: None,
                end_marker: None,
            })?;
            continue;
        }
        if let Some((id_raw, desc_raw)) = trimmed.split_once(':') {
            let id = id_raw.trim();
            if !id.is_empty() && !id.contains(' ') {
                graph.ensure_node(id, Some(id.to_owned()), Some(NodeShape::Rounded), None)?;
                if let Some(node) = graph.nodes.iter_mut().find(|n| n.id == id) {
                    node.lines.push(unquote(desc_raw));
                }
            }
        }
    }

    if graph.nodes.is_empty() {
        return Err(RenderError::EmptyDiagram);
    }
    Ok(graph)
}

fn resolve_state_node(
    graph: &mut FlowGraph,
    raw: &str,
    is_source: bool,
    start_counter: &mut usize,
    end_counter: &mut usize,
) -> Result<String, RenderError> {
    if raw == "[*]" {
        let id = if is_source {
            *start_counter += 1;
            format!("__start_{}", *start_counter)
        } else {
            *end_counter += 1;
            format!("__end_{}", *end_counter)
        };
        let label = if is_source { "Start" } else { "End" };
        graph.ensure_node(&id, Some(label.to_owned()), Some(NodeShape::Circle), None)?;
        if let Some(node) = graph.nodes.iter_mut().find(|n| n.id == id) {
            node.is_terminal = true;
        }
        return Ok(id);
    }
    graph.ensure_node(raw, None, Some(NodeShape::Rounded), None)?;
    Ok(raw.to_owned())
}
