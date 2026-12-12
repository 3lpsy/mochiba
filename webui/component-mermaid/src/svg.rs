//! Pure-Rust dark-mode SVG builder for parsed Mermaid diagrams.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::layout::{BoxLayout, layout_graph};
use crate::model::{Diagram, Direction, EdgeStyle, FlowGraph, RenderError};
use crate::parser::parse_diagram;
use crate::svg_charts::{render_mindmap, render_pie};
use crate::svg_extra::render_sequence;
use crate::svg_nodes::draw_node;
use crate::svg_util::{begin_svg, end_svg, escape_xml, truncate_label};

/// Parses and renders Mermaid source into a sanitized dark-mode SVG string.
pub fn render_svg(source: &str) -> Result<String, RenderError> {
    render_svg_with_prefix(source, "m")
}

/// Parses and renders Mermaid source using namespaced marker IDs (`{id_prefix}-*`).
pub fn render_svg_with_prefix(source: &str, id_prefix: &str) -> Result<String, RenderError> {
    let diagram = parse_diagram(source)?;
    Ok(match diagram {
        Diagram::Flowchart(graph) => render_flow(&graph, "Mermaid flowchart diagram", id_prefix),
        Diagram::State(graph) => render_flow(&graph, "Mermaid state diagram", id_prefix),
        Diagram::Class(graph) => render_flow(&graph, "Mermaid class diagram", id_prefix),
        Diagram::Er(graph) => render_flow(&graph, "Mermaid entity relationship diagram", id_prefix),
        Diagram::Sequence(seq) => render_sequence(&seq, id_prefix),
        Diagram::Mindmap(mind) => render_mindmap(&mind, id_prefix),
        Diagram::Pie(pie) => render_pie(&pie, id_prefix),
    })
}

fn render_flow(graph: &FlowGraph, aria_label: &str, id_prefix: &str) -> String {
    let layout = layout_graph(graph);
    let mut out = String::with_capacity(4096);
    begin_svg(&mut out, layout.width, layout.height, aria_label, id_prefix);

    for sg in &layout.subgraphs {
        let b = &sg.bounds;
        let _ = write!(
            out,
            r#"<g class="mermaid-subgraph"><rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" rx="8" fill="var(--raised, #111114)" fill-opacity="0.45" stroke="var(--border-strong, #2f2f37)" stroke-dasharray="4 3" stroke-width="1"/><text x="{:.1}" y="{:.1}" fill="var(--muted, #8b8b96)" font-family="var(--font-sans, sans-serif)" font-size="11" font-weight="600">{}</text></g>"#,
            b.x,
            b.y,
            b.width,
            b.height,
            b.x + 10.0,
            b.y + 16.0,
            escape_xml(&truncate_label(&sg.title, 40)),
        );
    }

    let index_of: BTreeMap<&str, usize> = graph
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    let horizontal = matches!(graph.direction, Direction::LeftRight | Direction::RightLeft);

    for edge in &graph.edges {
        let (Some(&u), Some(&v)) = (
            index_of.get(edge.from.as_str()),
            index_of.get(edge.to.as_str()),
        ) else {
            continue;
        };
        draw_edge(
            &mut out,
            &layout.nodes[u],
            &layout.nodes[v],
            edge,
            horizontal,
            id_prefix,
        );
    }

    for (node, rect) in graph.nodes.iter().zip(&layout.nodes) {
        draw_node(&mut out, node, rect);
    }

    end_svg(&mut out);
    out
}

#[allow(clippy::too_many_lines)]
fn draw_edge(
    out: &mut String,
    from: &BoxLayout,
    to: &BoxLayout,
    edge: &crate::model::GraphEdge,
    horizontal: bool,
    id_prefix: &str,
) {
    let (x1, y1, x2, y2) = if horizontal {
        if from.x <= to.x {
            (
                from.x + from.width,
                from.y + from.height * 0.5,
                to.x,
                to.y + to.height * 0.5,
            )
        } else {
            (
                from.x,
                from.y + from.height * 0.5,
                to.x + to.width,
                to.y + to.height * 0.5,
            )
        }
    } else if from.y <= to.y {
        (
            from.x + from.width * 0.5,
            from.y + from.height,
            to.x + to.width * 0.5,
            to.y,
        )
    } else {
        (
            from.x + from.width * 0.5,
            from.y,
            to.x + to.width * 0.5,
            to.y + to.height,
        )
    };

    let path = if horizontal {
        let mid_x = f64::midpoint(x1, x2);
        format!("M {x1:.1} {y1:.1} C {mid_x:.1} {y1:.1}, {mid_x:.1} {y2:.1}, {x2:.1} {y2:.1}")
    } else {
        let mid_y = f64::midpoint(y1, y2);
        format!("M {x1:.1} {y1:.1} C {x1:.1} {mid_y:.1}, {x2:.1} {mid_y:.1}, {x2:.1} {y2:.1}")
    };

    let (stroke, width, dash, marker_suffix) = match edge.style {
        EdgeStyle::Solid => (
            "var(--muted, #8b8b96)",
            "1.4",
            "",
            edge.has_arrow.then_some("arrow"),
        ),
        EdgeStyle::Dashed => (
            "var(--muted, #8b8b96)",
            "1.3",
            r#" stroke-dasharray="5 4""#,
            edge.has_arrow.then_some("arrow"),
        ),
        EdgeStyle::Thick => (
            "var(--accent, #3b82f6)",
            "2.2",
            "",
            edge.has_arrow.then_some("arrow-accent"),
        ),
    };
    let marker = marker_suffix.map_or_else(String::new, |suffix| {
        format!(r#" marker-end="url(#{id_prefix}-{suffix})""#)
    });
    let _ = write!(
        out,
        r#"<path d="{path}" fill="none" stroke="{stroke}" stroke-width="{width}"{dash}{marker}/>"#,
    );

    if let Some(start_card) = &edge.start_marker {
        let lx = x1 + (x2 - x1) * 0.16;
        let ly = y1 + (y2 - y1) * 0.16 - 5.0;
        let _ = write!(
            out,
            r#"<text x="{lx:.1}" y="{ly:.1}" text-anchor="middle" fill="var(--accent, #3b82f6)" font-family="var(--font-mono, monospace)" font-size="10">{}</text>"#,
            escape_xml(start_card)
        );
    }
    if let Some(end_card) = &edge.end_marker {
        let lx = x1 + (x2 - x1) * 0.84;
        let ly = y1 + (y2 - y1) * 0.84 - 5.0;
        let _ = write!(
            out,
            r#"<text x="{lx:.1}" y="{ly:.1}" text-anchor="middle" fill="var(--accent, #3b82f6)" font-family="var(--font-mono, monospace)" font-size="10">{}</text>"#,
            escape_xml(end_card)
        );
    }
    if let Some(label) = &edge.label {
        let mx = f64::midpoint(x1, x2);
        let my = f64::midpoint(y1, y2);
        let short = truncate_label(label, 28);
        #[allow(clippy::cast_precision_loss)]
        let badge_w = (short.chars().count() as f64 * 6.8 + 12.0).max(28.0);
        let _ = write!(
            out,
            r#"<rect x="{:.1}" y="{:.1}" width="{badge_w:.1}" height="18" rx="4" fill="var(--panel, #09090b)" stroke="var(--border-strong, #2f2f37)" stroke-width="0.8"/><text x="{mx:.1}" y="{:.1}" text-anchor="middle" fill="var(--muted, #8b8b96)" font-family="var(--font-sans, sans-serif)" font-size="11">{}</text>"#,
            mx - badge_w * 0.5,
            my - 9.0,
            my + 3.5,
            escape_xml(&short),
        );
    }
}
