//! SVG renderers for mindmap and pie Mermaid diagrams.

use std::fmt::Write as _;

use crate::model::{MindmapDiagram, PieDiagram};
use crate::svg_util::{begin_svg, end_svg, escape_xml, truncate_label};

#[allow(clippy::cast_precision_loss)]
fn place_mindmap_node(
    idx: usize,
    mind: &MindmapDiagram,
    coords: &mut [(f64, f64)],
    next_y: &mut f64,
    col_step: f64,
    row_step: f64,
) -> f64 {
    let node = &mind.nodes[idx];
    let x = 28.0 + node.depth as f64 * col_step;
    if node.children.is_empty() {
        let y = *next_y;
        *next_y += row_step;
        coords[idx] = (x, y);
        return y;
    }
    let mut ys = Vec::with_capacity(node.children.len());
    for &child in &node.children {
        ys.push(place_mindmap_node(
            child, mind, coords, next_y, col_step, row_step,
        ));
    }
    let first_y = ys.first().copied().unwrap_or(*next_y);
    let last_y = ys.last().copied().unwrap_or(*next_y);
    let mid_y = f64::midpoint(first_y, last_y);
    coords[idx] = (x, mid_y);
    mid_y
}

#[allow(clippy::cast_precision_loss)]
pub(crate) fn render_mindmap(mind: &MindmapDiagram, id_prefix: &str) -> String {
    let mut coords = vec![(0.0_f64, 0.0_f64); mind.nodes.len()];
    let mut next_y = 32.0_f64;
    let col_step = 180.0;
    let row_step = 42.0;

    place_mindmap_node(0, mind, &mut coords, &mut next_y, col_step, row_step);
    let max_depth = mind.nodes.iter().map(|n| n.depth).max().unwrap_or(0);
    let width = (56.0 + (max_depth as f64 + 1.0) * col_step).max(320.0);
    let height = (next_y + 24.0).max(120.0);

    let mut out = String::with_capacity(3072);
    begin_svg(
        &mut out,
        width,
        height,
        "Mermaid mindmap diagram",
        id_prefix,
    );

    for (idx, node) in mind.nodes.iter().enumerate() {
        let (px, py) = coords[idx];
        for &child in &node.children {
            let (cx, cy) = coords[child];
            let mx = f64::midpoint(px + 136.0, cx);
            let _ = write!(
                out,
                r#"<path d="M {:.1} {py:.1} C {mx:.1} {py:.1}, {mx:.1} {cy:.1}, {cx:.1} {cy:.1}" fill="none" stroke="var(--border-strong, #2f2f37)" stroke-width="1.3"/>"#,
                px + 136.0,
            );
        }
    }
    for (idx, node) in mind.nodes.iter().enumerate() {
        let (x, y) = coords[idx];
        let (fill, stroke) = if node.depth == 0 {
            (
                "var(--accent-soft, rgba(59,130,246,0.14))",
                "var(--accent, #3b82f6)",
            )
        } else {
            ("var(--raised, #111114)", "var(--border-strong, #2f2f37)")
        };
        let _ = write!(
            out,
            r#"<rect x="{x:.1}" y="{:.1}" width="136" height="30" rx="15" fill="{fill}" stroke="{stroke}" stroke-width="1.2"/><text x="{:.1}" y="{:.1}" text-anchor="middle" fill="var(--text, #f4f4f5)" font-family="var(--font-sans, sans-serif)" font-size="12">{}</text>"#,
            y - 15.0,
            x + 68.0,
            y + 4.0,
            escape_xml(&truncate_label(&node.label, 18))
        );
    }

    end_svg(&mut out);
    out
}

#[allow(clippy::cast_precision_loss)]
pub(crate) fn render_pie(pie: &PieDiagram, id_prefix: &str) -> String {
    const PALETTE: &[&str] = &[
        "var(--accent, #3b82f6)",
        "var(--success, #34d399)",
        "var(--warning, #fbbf24)",
        "var(--danger, #f87171)",
        "#a78bfa",
        "#38bdf8",
        "#fb7185",
        "#2dd4bf",
    ];
    let total: f64 = pie.slices.iter().map(|s| s.value).sum();
    let top_pad: f64 = if pie.title.is_some() { 40.0 } else { 20.0 };
    let radius: f64 = 84.0;
    let cx: f64 = 116.0;
    let cy: f64 = top_pad + radius + 8.0;
    let legend_x: f64 = cx + radius + 36.0;
    let legend_h: f64 = pie.slices.len() as f64 * 24.0 + 16.0;
    let height = (top_pad + radius * 2.0 + 28.0).max(top_pad + legend_h + 20.0);
    let width = 460.0;

    let mut out = String::with_capacity(2048);
    begin_svg(&mut out, width, height, "Mermaid pie chart", id_prefix);

    if let Some(title) = &pie.title {
        let _ = write!(
            out,
            r#"<text x="20" y="26" fill="var(--text, #f4f4f5)" font-family="var(--font-sans, sans-serif)" font-size="13.5" font-weight="600">{}</text>"#,
            escape_xml(&truncate_label(title, 48))
        );
    }

    let mut angle = -std::f64::consts::FRAC_PI_2;
    for (idx, slice) in pie.slices.iter().enumerate() {
        let fraction = if total > 0.0 {
            slice.value / total
        } else {
            0.0
        };
        let sweep = fraction * std::f64::consts::TAU;
        let color = PALETTE[idx % PALETTE.len()];
        if pie.slices.len() == 1 || fraction >= 0.999 {
            let _ = write!(
                out,
                r#"<circle cx="{cx:.1}" cy="{cy:.1}" r="{radius:.1}" fill="{color}" stroke="var(--panel, #09090b)" stroke-width="1.5"/>"#,
            );
        } else {
            let end_angle = angle + sweep;
            let x1 = cx + radius * angle.cos();
            let y1 = cy + radius * angle.sin();
            let x2 = cx + radius * end_angle.cos();
            let y2 = cy + radius * end_angle.sin();
            let large = usize::from(sweep > std::f64::consts::PI);
            let _ = write!(
                out,
                r#"<path d="M {cx:.1} {cy:.1} L {x1:.1} {y1:.1} A {radius:.1} {radius:.1} 0 {large} 1 {x2:.1} {y2:.1} Z" fill="{color}" stroke="var(--panel, #09090b)" stroke-width="1.5"/>"#,
            );
            angle = end_angle;
        }
        let ly = top_pad + 18.0 + idx as f64 * 24.0;
        let pct = fraction * 100.0;
        let _ = write!(
            out,
            r#"<rect x="{legend_x:.1}" y="{:.1}" width="11" height="11" rx="2.5" fill="{color}"/><text x="{:.1}" y="{ly:.1}" fill="var(--text, #f4f4f5)" font-family="var(--font-sans, sans-serif)" font-size="12">{} ({pct:.1}%)</text>"#,
            ly - 10.0,
            legend_x + 18.0,
            escape_xml(&truncate_label(&slice.label, 24)),
        );
    }

    end_svg(&mut out);
    out
}
