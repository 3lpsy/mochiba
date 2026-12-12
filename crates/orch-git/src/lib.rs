//! Bounded Git operations for explicitly authorized local workspaces.
mod execute;
mod process;
mod status;

pub use execute::execute;

mod export;
mod operations;
mod review;
#[cfg(test)]
mod tests;
pub use export::Export;

mod placement;
pub use placement::Placement;
