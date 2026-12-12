#![allow(non_snake_case)]
mod clone_form;
mod model;
mod popup;
mod view;
pub use model::{LaunchWorkspace, resolve};
pub use view::{WorkspaceCatalog, WorkspacePicker, use_workspaces};
#[cfg(test)]
mod tests;
