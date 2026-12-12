#![allow(non_snake_case)]

mod fallback;
mod layout;
mod layout_boxes;
mod model;
mod parser;
mod svg;
mod svg_charts;
mod svg_extra;
mod svg_nodes;
mod svg_util;
mod view;

pub use model::{
    Diagram, Direction, EdgeStyle, MAX_MERMAID_EDGES, MAX_MERMAID_NODES, MAX_MERMAID_SOURCE_BYTES,
    NodeShape, RenderError,
};
pub use parser::parse_diagram;
pub use svg::{render_svg, render_svg_with_prefix};
pub use view::MermaidBlock;

#[cfg(test)]
mod tests;
