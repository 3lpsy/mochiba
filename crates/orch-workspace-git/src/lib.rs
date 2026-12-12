//! Trusted Git acquisition and independent workspace copies. Never runs in a harness.
mod acquire;
mod acquire_helpers;
mod auth;
mod error;
mod materialize;
mod model;
mod pinned_proxy;
mod process;
mod snapshot;
mod stage;
mod storage;
mod tree;
pub use acquire::{GitAcquirer, PinnedOrigin, private_root as ensure_private_cache};
pub use auth::{CredentialSource, GitCredentials};
pub use error::{GitError, GitFailure};
pub use materialize::{MaterializedWorkspace, materialize};
pub use model::{
    AcquisitionPolicy, AcquisitionRequest, GitReference, Limits, Repository, TrustedOrigin,
};
pub use snapshot::{Manifest, Snapshot, import_snapshot};
pub use stage::{StagedBundle, stage_bundle, stage_bundle_from_checkout, stage_snapshot};
#[cfg(test)]
mod tests;

mod artifact;
pub use artifact::WorkspaceArtifactSource;

mod credential_source;
pub use credential_source::WorkspaceCredentialSource;

mod worktree;
pub use worktree::materialize_worktree;
mod publish;
pub use publish::{PushOptions, push_bundle, push_bundle_with_options};
mod trust;
pub use trust::{read_ca_pem_file, read_ssh_known_hosts_file};
