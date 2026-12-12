//! Sugiyama-style layered layout with topological ranking and barycenter crossing reduction.

use std::collections::{BTreeMap, VecDeque};

use crate::layout_boxes::{compute_subgraphs, measure_node};
use crate::model::{Direction, FlowGraph};

#[derive(Debug, Clone)]
pub(crate) struct BoxLayout {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone)]
pub(crate) struct SubgraphBox {
    pub title: String,
    pub bounds: BoxLayout,
}

#[derive(Debug, Clone)]
pub(crate) struct GraphLayout {
    pub width: f64,
    pub height: f64,
    pub nodes: Vec<BoxLayout>,
    pub subgraphs: Vec<SubgraphBox>,
}

const PAD_X: f64 = 28.0;
const PAD_Y: f64 = 28.0;
const GAP_RANK: f64 = 58.0;
const GAP_ORDER: f64 = 32.0;

#[allow(clippy::cast_precision_loss, clippy::too_many_lines)]
pub(crate) fn layout_graph(graph: &FlowGraph) -> GraphLayout {
    let n = graph.nodes.len();
    let index_of: BTreeMap<&str, usize> = graph
        .nodes
        .iter()
        .enumerate()
        .map(|(i, node)| (node.id.as_str(), i))
        .collect();

    let mut adj = vec![Vec::<usize>::new(); n];
    let mut rev = vec![Vec::<usize>::new(); n];
    let mut indegree = vec![0_usize; n];
    for edge in &graph.edges {
        if let (Some(&u), Some(&v)) = (
            index_of.get(edge.from.as_str()),
            index_of.get(edge.to.as_str()),
        ) && u != v
        {
            adj[u].push(v);
            rev[v].push(u);
            indegree[v] += 1;
        }
    }

    // Kahn topological ranking; cycles fall back cleanly to their discovery order.
    let mut rank = vec![0_usize; n];
    let mut queue: VecDeque<usize> = (0..n).filter(|&i| indegree[i] == 0).collect();
    let mut visited = vec![false; n];
    while let Some(u) = queue.pop_front() {
        visited[u] = true;
        for &v in &adj[u] {
            rank[v] = rank[v].max(rank[u] + 1);
            indegree[v] = indegree[v].saturating_sub(1);
            if indegree[v] == 0 {
                queue.push_back(v);
            }
        }
    }
    for u in 0..n {
        if !visited[u] {
            for &v in &adj[u] {
                if rank[v] <= rank[u] && rank[u] < n {
                    rank[v] = rank[u] + 1;
                }
            }
        }
    }

    let max_rank = rank.iter().copied().max().unwrap_or(0);
    let mut layers: Vec<Vec<usize>> = vec![Vec::new(); max_rank + 1];
    for (i, &r) in rank.iter().enumerate() {
        layers[r].push(i);
    }

    // Two barycenter sweeps reduce edge crossings between adjacent ranks.
    let mut pos = vec![0.0_f64; n];
    for _ in 0..2 {
        for layer in &layers {
            for (idx, &node) in layer.iter().enumerate() {
                pos[node] = idx as f64;
            }
        }
        for layer in layers.iter_mut().skip(1) {
            layer.sort_by(|&a, &b| {
                barycenter(&rev[a], &pos)
                    .total_cmp(&barycenter(&rev[b], &pos))
                    .then_with(|| a.cmp(&b))
            });
        }
        for r in (0..layers.len().saturating_sub(1)).rev() {
            for (idx, &node) in layers[r + 1].iter().enumerate() {
                pos[node] = idx as f64;
            }
            layers[r].sort_by(|&a, &b| {
                barycenter(&adj[a], &pos)
                    .total_cmp(&barycenter(&adj[b], &pos))
                    .then_with(|| a.cmp(&b))
            });
        }
    }

    if matches!(graph.direction, Direction::BottomTop | Direction::RightLeft) {
        layers.reverse();
    }

    let sizes: Vec<(f64, f64)> = graph.nodes.iter().map(measure_node).collect();
    let horizontal = matches!(graph.direction, Direction::LeftRight | Direction::RightLeft);
    let mut boxes = vec![
        BoxLayout {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 40.0,
        };
        n
    ];

    let mut primary = if horizontal { PAD_X } else { PAD_Y };
    let mut max_secondary: f64 = 0.0;
    let layer_spans: Vec<f64> = layers
        .iter()
        .map(|layer| {
            let sum: f64 = layer
                .iter()
                .map(|&i| if horizontal { sizes[i].1 } else { sizes[i].0 })
                .sum();
            sum + GAP_ORDER * layer.len().saturating_sub(1) as f64
        })
        .collect();
    let widest_layer = layer_spans.iter().copied().fold(0.0_f64, f64::max);

    for (layer_idx, layer) in layers.iter().enumerate() {
        let depth = layer
            .iter()
            .map(|&i| if horizontal { sizes[i].0 } else { sizes[i].1 })
            .fold(0.0_f64, f64::max);
        let mut secondary = (if horizontal { PAD_Y } else { PAD_X })
            + (widest_layer - layer_spans[layer_idx]) * 0.5;
        for &i in layer {
            let (w, h) = sizes[i];
            if horizontal {
                boxes[i] = BoxLayout {
                    x: primary + (depth - w) * 0.5,
                    y: secondary,
                    width: w,
                    height: h,
                };
                secondary += h + GAP_ORDER;
            } else {
                boxes[i] = BoxLayout {
                    x: secondary,
                    y: primary + (depth - h) * 0.5,
                    width: w,
                    height: h,
                };
                secondary += w + GAP_ORDER;
            }
        }
        max_secondary = max_secondary.max(secondary);
        primary += depth + GAP_RANK;
    }

    let subgraphs = compute_subgraphs(graph, &boxes);

    let (width, height) = if horizontal {
        (
            (primary - GAP_RANK + PAD_X).max(240.0),
            (max_secondary - GAP_ORDER + PAD_Y).max(120.0),
        )
    } else {
        (
            (max_secondary - GAP_ORDER + PAD_X).max(240.0),
            (primary - GAP_RANK + PAD_Y).max(120.0),
        )
    };

    GraphLayout {
        width,
        height,
        nodes: boxes,
        subgraphs,
    }
}

#[allow(clippy::cast_precision_loss)]
fn barycenter(neighbors: &[usize], pos: &[f64]) -> f64 {
    if neighbors.is_empty() {
        return f64::MAX;
    }
    let sum: f64 = neighbors.iter().map(|&idx| pos[idx]).sum();
    sum / neighbors.len() as f64
}
