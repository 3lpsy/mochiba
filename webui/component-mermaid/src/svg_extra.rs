//! SVG renderer for Mermaid sequence diagrams.

use std::fmt::Write as _;

use crate::model::{SeqItem, SequenceDiagram};
use crate::svg_util::{begin_svg, end_svg, escape_xml, truncate_label};

#[allow(clippy::cast_precision_loss, clippy::too_many_lines)]
pub(crate) fn render_sequence(seq: &SequenceDiagram, id_prefix: &str) -> String {
    let lane_gap = 156.0;
    let pad_x = 32.0;
    let top_y = 22.0;
    let box_w = 122.0;
    let box_h = 34.0;
    let row_h = 38.0;

    let count = seq.participants.len().max(1);
    let width = (pad_x * 2.0 + (count as f64 - 1.0) * lane_gap + box_w).max(320.0);
    let rows = seq.items.len().max(1);
    let lifeline_top = top_y + box_h;
    let lifeline_bottom = lifeline_top + 24.0 + rows as f64 * row_h + 18.0;
    let height = lifeline_bottom + box_h + 22.0;

    let lane_x = |idx: usize| pad_x + box_w * 0.5 + idx as f64 * lane_gap;
    let mut out = String::with_capacity(4096);
    begin_svg(
        &mut out,
        width,
        height,
        "Mermaid sequence diagram",
        id_prefix,
    );

    for (idx, p) in seq.participants.iter().enumerate() {
        let cx = lane_x(idx);
        let x = cx - box_w * 0.5;
        let label = escape_xml(&truncate_label(&p.label, 18));
        let stroke = if p.is_actor {
            "var(--accent, #3b82f6)"
        } else {
            "var(--border-strong, #2f2f37)"
        };
        let _ = write!(
            out,
            r#"<line x1="{cx:.1}" y1="{lifeline_top:.1}" x2="{cx:.1}" y2="{lifeline_bottom:.1}" stroke="var(--border-strong, #2f2f37)" stroke-dasharray="4 4" stroke-width="1"/>"#,
        );
        for y in [top_y, lifeline_bottom] {
            let _ = write!(
                out,
                r#"<rect x="{x:.1}" y="{y:.1}" width="{box_w:.1}" height="{box_h:.1}" rx="6" fill="var(--raised, #111114)" stroke="{stroke}" stroke-width="1.2"/><text x="{cx:.1}" y="{:.1}" text-anchor="middle" fill="var(--text, #f4f4f5)" font-family="var(--font-sans, sans-serif)" font-size="12" font-weight="500">{label}</text>"#,
                y + 21.0
            );
        }
    }

    let mut y = lifeline_top + 28.0;
    let mut block_stack: Vec<f64> = Vec::new();
    for item in &seq.items {
        match item {
            SeqItem::Message {
                from,
                to,
                label,
                is_dashed,
                is_cross,
            } => {
                let x1 = lane_x(*from);
                let x2 = lane_x(*to);
                let dash = if *is_dashed {
                    r#" stroke-dasharray="5 3""#
                } else {
                    ""
                };
                let suffix = if *is_cross { "cross" } else { "arrow" };
                let marker = format!(r#" marker-end="url(#{id_prefix}-{suffix})""#);
                if from == to {
                    let _ = write!(
                        out,
                        r#"<path d="M {x1:.1} {y:.1} H {:.1} V {:.1} H {x1:.1}" fill="none" stroke="var(--muted, #8b8b96)" stroke-width="1.3"{dash}{marker}/>"#,
                        x1 + 38.0,
                        y + 18.0
                    );
                    let _ = write!(
                        out,
                        r#"<text x="{:.1}" y="{:.1}" fill="var(--text, #f4f4f5)" font-family="var(--font-sans, sans-serif)" font-size="11.5">{}</text>"#,
                        x1 + 44.0,
                        y + 12.0,
                        escape_xml(&truncate_label(label, 28))
                    );
                } else {
                    let _ = write!(
                        out,
                        r#"<line x1="{x1:.1}" y1="{y:.1}" x2="{x2:.1}" y2="{y:.1}" stroke="var(--muted, #8b8b96)" stroke-width="1.4"{dash}{marker}/>"#,
                    );
                    let _ = write!(
                        out,
                        r#"<text x="{:.1}" y="{:.1}" text-anchor="middle" fill="var(--text, #f4f4f5)" font-family="var(--font-sans, sans-serif)" font-size="11.5">{}</text>"#,
                        f64::midpoint(x1, x2),
                        y - 6.0,
                        escape_xml(&truncate_label(label, 34))
                    );
                }
            }
            SeqItem::Note { participants, text } => {
                let min_x = participants
                    .iter()
                    .map(|&i| lane_x(i))
                    .fold(f64::INFINITY, f64::min)
                    - 56.0;
                let max_x = participants
                    .iter()
                    .map(|&i| lane_x(i))
                    .fold(0.0_f64, f64::max)
                    + 56.0;
                let nw = (max_x - min_x).max(112.0);
                let _ = write!(
                    out,
                    r#"<rect x="{min_x:.1}" y="{:.1}" width="{nw:.1}" height="24" rx="4" fill="var(--accent-soft, rgba(59,130,246,0.14))" stroke="var(--accent, #3b82f6)" stroke-width="0.9"/><text x="{:.1}" y="{:.1}" text-anchor="middle" fill="var(--text, #f4f4f5)" font-family="var(--font-sans, sans-serif)" font-size="11">{}</text>"#,
                    y - 12.0,
                    min_x + nw * 0.5,
                    y + 4.0,
                    escape_xml(&truncate_label(text, 34))
                );
            }
            SeqItem::BlockStart { kind, label } => {
                block_stack.push(y - 14.0);
                let tag = if label.is_empty() {
                    kind.clone()
                } else {
                    format!("{kind} [{label}]")
                };
                let _ = write!(
                    out,
                    r#"<rect x="16" y="{:.1}" width="{:.1}" height="20" rx="4" fill="var(--raised, #111114)" stroke="var(--border-strong, #2f2f37)" stroke-width="1"/><text x="24" y="{:.1}" fill="var(--accent, #3b82f6)" font-family="var(--font-mono, monospace)" font-size="10.5" font-weight="600">{}</text>"#,
                    y - 14.0,
                    width - 32.0,
                    y,
                    escape_xml(&truncate_label(&tag, 42))
                );
            }
            SeqItem::BlockDivider { label } => {
                let _ = write!(
                    out,
                    r#"<line x1="16" y1="{y:.1}" x2="{:.1}" y2="{y:.1}" stroke="var(--border-strong, #2f2f37)" stroke-dasharray="4 3" stroke-width="1"/><text x="24" y="{:.1}" fill="var(--muted, #8b8b96)" font-family="var(--font-mono, monospace)" font-size="10.5">else {}</text>"#,
                    width - 16.0,
                    y - 4.0,
                    escape_xml(&truncate_label(label, 34))
                );
            }
            SeqItem::BlockEnd => {
                if let Some(start_y) = block_stack.pop() {
                    let _ = write!(
                        out,
                        r#"<rect x="16" y="{start_y:.1}" width="{:.1}" height="{:.1}" rx="6" fill="none" stroke="var(--border-strong, #2f2f37)" stroke-width="1"/>"#,
                        width - 32.0,
                        (y - start_y).max(20.0)
                    );
                }
            }
        }
        y += row_h;
    }

    end_svg(&mut out);
    out
}
