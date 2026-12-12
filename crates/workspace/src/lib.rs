//! Workspace identity, placement requirements, and transfer policy, independent of file storage.
mod clone;
mod model;
mod validation;

pub use clone::CloneWorkspaceRequest;
pub use model::*;
pub use validation::WorkspaceError;

#[cfg(test)]
mod tests;

mod worktree;
pub use worktree::CreateWorktree;
