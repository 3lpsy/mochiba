//! Flowchart and graph parser supporting directions, node shapes, edges, and subgraphs.

use crate::model::{Direction, EdgeStyle, FlowGraph, GraphEdge, RenderError, Subgraph};
use crate::parser::dispatch::unquote;
pub(super) use crate::parser::nodes::parse_node_token;

pub(super) fn parse(header: &str, body: &[String]) -> Result<FlowGraph, RenderError> {
    let direction = match header.split_whitespace().nth(1).unwrap_or("TD") {
        "LR" => Direction::LeftRight,
        "RL" => Direction::RightLeft,
        "BT" => Direction::BottomTop,
        _ => Direction::TopDown,
    };
    let mut graph = FlowGraph {
        direction,
        nodes: Vec::new(),
        edges: Vec::new(),
        subgraphs: Vec::new(),
    };
    let mut active_subgraphs: Vec<usize> = Vec::new();

    for line in body {
        for statement in split_statements(line) {
            let stmt = statement.trim();
            if stmt.is_empty() {
                continue;
            }
            if let Some(rest) = stmt.strip_prefix("subgraph ") {
                let title = parse_subgraph_title(rest);
                let idx = graph.subgraphs.len();
                graph.subgraphs.push(Subgraph { title });
                active_subgraphs.push(idx);
                continue;
            }
            if stmt == "end" {
                active_subgraphs.pop();
                continue;
            }
            if stmt.starts_with("direction ") || stmt.starts_with("class ") {
                continue;
            }
            let current_sg = active_subgraphs.last().copied();
            parse_statement(&mut graph, stmt, current_sg)?;
        }
    }

    if graph.nodes.is_empty() {
        return Err(RenderError::EmptyDiagram);
    }
    Ok(graph)
}

fn split_statements(line: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut in_quotes = false;
    let mut start = 0;
    for (idx, ch) in line.char_indices() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch == ';' && !in_quotes {
            parts.push(&line[start..idx]);
            start = idx + 1;
        }
    }
    parts.push(&line[start..]);
    parts
}

fn parse_subgraph_title(rest: &str) -> String {
    let trimmed = rest.trim();
    if let Some(open) = trimmed.find('[')
        && let Some(close) = trimmed.rfind(']')
        && close > open
    {
        return unquote(&trimmed[open + 1..close]);
    }
    unquote(trimmed)
}

fn parse_statement(
    graph: &mut FlowGraph,
    stmt: &str,
    subgraph: Option<usize>,
) -> Result<(), RenderError> {
    if let Some((left, op, right)) = find_edge(stmt) {
        let (from_id, from_label, from_shape) = parse_node_token(left);
        if from_id.is_empty() {
            return Ok(());
        }
        graph.ensure_node(&from_id, from_label, from_shape, subgraph)?;
        // Handle chained edges such as `A --> B --> C`.
        let (target_chunk, tail) = if let Some((next_left, _, _)) = find_edge(right) {
            (next_left, Some(right))
        } else {
            (right, None)
        };
        let (to_id, to_label, to_shape) = parse_node_token(target_chunk);
        if !to_id.is_empty() {
            graph.ensure_node(&to_id, to_label, to_shape, subgraph)?;
            graph.push_edge(GraphEdge {
                from: from_id,
                to: to_id,
                label: op.label,
                style: op.style,
                has_arrow: op.has_arrow,
                start_marker: None,
                end_marker: None,
            })?;
        }
        if let Some(rest) = tail {
            parse_statement(graph, rest, subgraph)?;
        }
        return Ok(());
    }
    let (id, label, shape) = parse_node_token(stmt);
    if !id.is_empty() {
        graph.ensure_node(&id, label, shape, subgraph)?;
    }
    Ok(())
}

struct ParsedEdgeOp {
    label: Option<String>,
    style: EdgeStyle,
    has_arrow: bool,
}

fn find_edge(stmt: &str) -> Option<(&str, ParsedEdgeOp, &str)> {
    const OPS: &[(&str, EdgeStyle, bool)] = &[
        ("-.->", EdgeStyle::Dashed, true),
        ("-.-", EdgeStyle::Dashed, false),
        ("==>", EdgeStyle::Thick, true),
        ("===", EdgeStyle::Thick, false),
        ("-->", EdgeStyle::Solid, true),
        ("---", EdgeStyle::Solid, false),
    ];

    let mut bracket_depth: i32 = 0;
    let mut in_quote = false;
    // Iterate by UTF-8 char boundaries so multi-byte text outside quotes/brackets never panics.
    for (i, ch) in stmt.char_indices() {
        if ch == '"' {
            in_quote = !in_quote;
            continue;
        }
        if !in_quote {
            match ch {
                '[' | '(' | '{' => bracket_depth += 1,
                ']' | ')' | '}' => bracket_depth = (bracket_depth - 1).max(0),
                _ => {}
            }
            if bracket_depth == 0 {
                // Support inline label form `-- label -->` or `-. label .->`.
                if let Some(inline) = try_inline_label(stmt, i) {
                    return Some(inline);
                }
                for &(token, style, has_arrow) in OPS {
                    if stmt[i..].starts_with(token) {
                        let left = stmt[..i].trim();
                        let after = stmt[i + token.len()..].trim();
                        let (label, right) = extract_pipe_label(after);
                        return Some((
                            left,
                            ParsedEdgeOp {
                                label,
                                style,
                                has_arrow,
                            },
                            right,
                        ));
                    }
                }
            }
        }
    }
    None
}

fn try_inline_label(stmt: &str, start: usize) -> Option<(&str, ParsedEdgeOp, &str)> {
    let rest = &stmt[start..];
    if let Some(after) = rest.strip_prefix("-- ")
        && let Some(end) = after.find(" -->")
    {
        let label = after[..end].trim();
        let right = after[end + 4..].trim();
        return Some((
            stmt[..start].trim(),
            ParsedEdgeOp {
                label: (!label.is_empty()).then(|| unquote(label)),
                style: EdgeStyle::Solid,
                has_arrow: true,
            },
            right,
        ));
    }
    if let Some(after) = rest.strip_prefix("-. ")
        && let Some(end) = after.find(" .->")
    {
        let label = after[..end].trim();
        let right = after[end + 4..].trim();
        return Some((
            stmt[..start].trim(),
            ParsedEdgeOp {
                label: (!label.is_empty()).then(|| unquote(label)),
                style: EdgeStyle::Dashed,
                has_arrow: true,
            },
            right,
        ));
    }
    None
}

fn extract_pipe_label(after: &str) -> (Option<String>, &str) {
    if let Some(rest) = after.strip_prefix('|')
        && let Some(end) = rest.find('|')
    {
        let label = unquote(&rest[..end]);
        return ((!label.is_empty()).then_some(label), rest[end + 1..].trim());
    }
    (None, after)
}
