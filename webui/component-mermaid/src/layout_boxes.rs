//! Node sizing and subgraph bounding-box helpers for Mermaid graph layout.

use crate::layout::{BoxLayout, SubgraphBox};
use crate::model::{FlowGraph, GraphNode, NodeShape};

pub(crate) fn compute_subgraphs(graph: &FlowGraph, boxes: &[BoxLayout]) -> Vec<SubgraphBox> {
    let mut subgraphs = Vec::new();
    for (sg_idx, sg) in graph.subgraphs.iter().enumerate() {
        let members: Vec<&BoxLayout> = graph
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.subgraph == Some(sg_idx))
            .map(|(i, _)| &boxes[i])
            .collect();
        if members.is_empty() {
            continue;
        }
        let min_x = members.iter().map(|b| b.x).fold(f64::INFINITY, f64::min) - 14.0;
        let min_y = members.iter().map(|b| b.y).fold(f64::INFINITY, f64::min) - 26.0;
        let max_x = members
            .iter()
            .map(|b| b.x + b.width)
            .fold(0.0_f64, f64::max)
            + 14.0;
        let max_y = members
            .iter()
            .map(|b| b.y + b.height)
            .fold(0.0_f64, f64::max)
            + 14.0;
        subgraphs.push(SubgraphBox {
            title: sg.title.clone(),
            bounds: BoxLayout {
                x: min_x.max(4.0),
                y: min_y.max(4.0),
                width: (max_x - min_x.max(4.0)).max(60.0),
                height: (max_y - min_y.max(4.0)).max(50.0),
            },
        });
    }
    subgraphs
}

#[allow(clippy::cast_precision_loss)]
pub(crate) fn measure_node(node: &GraphNode) -> (f64, f64) {
    if node.is_terminal {
        return (24.0, 24.0);
    }
    let max_chars = node
        .lines
        .iter()
        .map(|line| line.chars().count())
        .chain(std::iter::once(node.label.chars().count()))
        .max()
        .unwrap_or(4)
        .clamp(4, 34);
    let base_w = (max_chars as f64 * 7.6 + 28.0).clamp(84.0, 280.0);
    let extra_h = node.lines.len() as f64 * 16.0 + if node.lines.is_empty() { 0.0 } else { 10.0 };
    match node.shape {
        NodeShape::Diamond => ((base_w * 1.15).max(108.0), (54.0 + extra_h).max(58.0)),
        NodeShape::Circle => {
            let d = (base_w * 0.65).clamp(48.0, 96.0);
            (d, d)
        }
        _ => (base_w, 38.0 + extra_h),
    }
}
