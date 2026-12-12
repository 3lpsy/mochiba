#![allow(non_snake_case)]

mod handle;
mod model;
mod state;

pub use handle::ResizeHandle;
pub use model::{Axis, PanelSizes};
pub use state::use_panel_sizes;

/// Stylesheet for panel resize handles and resizable dock geometry.
pub const STYLE: &str = include_str!("style.css");

#[cfg(test)]
mod tests;
