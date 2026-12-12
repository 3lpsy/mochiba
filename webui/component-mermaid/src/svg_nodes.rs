//! SVG node-shape rendering for directed Mermaid graph diagrams.

use std::fmt::Write as _;

use crate::layout::BoxLayout;
use crate::model::{GraphNode, NodeShape};
use crate::svg_util::{escape_xml, truncate_label};

#[allow(clippy::too_many_lines)]
pub(crate) fn draw_node(out: &mut String, node: &GraphNode, b: &BoxLayout) {
    let cx = b.x + b.width * 0.5;
    let cy = b.y + b.height * 0.5;
    if node.is_terminal {
        let r = b.width * 0.42;
        let _ = write!(
            out,
            r#"<circle cx="{cx:.1}" cy="{cy:.1}" r="{r:.1}" fill="var(--accent, #3b82f6)" stroke="var(--border-strong, #2f2f37)" stroke-width="1.5"/>"#,
        );
        return;
    }

    match node.shape {
        NodeShape::Rect => {
            let _ = write!(
                out,
                r#"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" rx="5" fill="var(--raised, #111114)" stroke="var(--border-strong, #2f2f37)" stroke-width="1.2"/>"#,
                b.x, b.y, b.width, b.height
            );
        }
        NodeShape::Rounded => {
            let _ = write!(
                out,
                r#"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" rx="12" fill="var(--raised, #111114)" stroke="var(--border-strong, #2f2f37)" stroke-width="1.2"/>"#,
                b.x, b.y, b.width, b.height
            );
        }
        NodeShape::Stadium => {
            let rx = b.height * 0.5;
            let _ = write!(
                out,
                r#"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" rx="{rx:.1}" fill="var(--accent-soft, rgba(59,130,246,0.14))" stroke="var(--accent, #3b82f6)" stroke-width="1.2"/>"#,
                b.x, b.y, b.width, b.height
            );
        }
        NodeShape::Diamond => {
            let _ = write!(
                out,
                r#"<polygon points="{cx:.1},{:.1} {:.1},{cy:.1} {cx:.1},{:.1} {:.1},{cy:.1}" fill="var(--raised, #111114)" stroke="var(--accent, #3b82f6)" stroke-width="1.2"/>"#,
                b.y,
                b.x + b.width,
                b.y + b.height,
                b.x
            );
        }
        NodeShape::Circle => {
            let r = b.width.min(b.height) * 0.5;
            let _ = write!(
                out,
                r#"<circle cx="{cx:.1}" cy="{cy:.1}" r="{r:.1}" fill="var(--raised, #111114)" stroke="var(--border-strong, #2f2f37)" stroke-width="1.2"/>"#,
            );
        }
        NodeShape::Hexagon => {
            let inset = 12.0_f64.min(b.width * 0.2);
            let _ = write!(
                out,
                r#"<polygon points="{:.1},{:.1} {:.1},{:.1} {:.1},{cy:.1} {:.1},{:.1} {:.1},{:.1} {:.1},{cy:.1}" fill="var(--raised, #111114)" stroke="var(--border-strong, #2f2f37)" stroke-width="1.2"/>"#,
                b.x + inset,
                b.y,
                b.x + b.width - inset,
                b.y,
                b.x + b.width,
                b.x + b.width - inset,
                b.y + b.height,
                b.x + inset,
                b.y + b.height,
                b.x
            );
        }
        NodeShape::Subroutine => {
            let _ = write!(
                out,
                r#"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" rx="4" fill="var(--raised, #111114)" stroke="var(--border-strong, #2f2f37)" stroke-width="1.2"/><line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}" stroke="var(--border-strong, #2f2f37)" stroke-width="1"/><line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}" stroke="var(--border-strong, #2f2f37)" stroke-width="1"/>"#,
                b.x,
                b.y,
                b.width,
                b.height,
                b.x + 8.0,
                b.y,
                b.x + 8.0,
                b.y + b.height,
                b.x + b.width - 8.0,
                b.y,
                b.x + b.width - 8.0,
                b.y + b.height,
            );
        }
        NodeShape::Cylinder => {
            let _ = write!(
                out,
                r#"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" rx="10" fill="var(--raised, #111114)" stroke="var(--success, #34d399)" stroke-width="1.2"/>"#,
                b.x, b.y, b.width, b.height
            );
        }
    }

    let title = escape_xml(&truncate_label(&node.label, 34));
    if node.lines.is_empty() {
        let _ = write!(
            out,
            r#"<text x="{cx:.1}" y="{:.1}" text-anchor="middle" fill="var(--text, #f4f4f5)" font-family="var(--font-sans, sans-serif)" font-size="12.5" font-weight="500">{title}</text>"#,
            cy + 4.2,
        );
    } else {
        let header_y = b.y + 20.0;
        let sep_y = b.y + 28.0;
        let _ = write!(
            out,
            r#"<text x="{cx:.1}" y="{header_y:.1}" text-anchor="middle" fill="var(--text, #f4f4f5)" font-family="var(--font-sans, sans-serif)" font-size="12" font-weight="600">{title}</text><line x1="{:.1}" y1="{sep_y:.1}" x2="{:.1}" y2="{sep_y:.1}" stroke="var(--border-strong, #2f2f37)" stroke-width="0.9"/>"#,
            b.x,
            b.x + b.width,
        );
        for (idx, line) in node.lines.iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let ly = sep_y + 15.0 + idx as f64 * 16.0;
            let _ = write!(
                out,
                r#"<text x="{:.1}" y="{ly:.1}" fill="var(--muted, #8b8b96)" font-family="var(--font-mono, monospace)" font-size="11">{}</text>"#,
                b.x + 10.0,
                escape_xml(&truncate_label(line, 34)),
            );
        }
    }
}
