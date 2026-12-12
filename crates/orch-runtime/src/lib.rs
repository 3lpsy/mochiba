//! Backend-neutral process launch and supervision contracts.

mod backend;
mod environment;
mod error;
mod launch;
mod process;
mod pty;
mod reconcile;
mod termination;

pub use backend::{BackendKind, ExecutionBackend, HostIdentity, ProcessInspection};
pub use environment::{EnvironmentValue, EnvironmentVariables, SecretString};
pub use error::RuntimeError;
pub use launch::{
    LaunchSpec, MAX_PUBLISHED_PORTS, Mount, NetworkIsolationSpec, NetworkPolicy, PublishedPort,
    ResourceLimits, RuntimeIdentity, StagedWorkspaceInput,
};
pub use process::{ProcessEndpoint, ProcessExit, ProcessSignal, RunningProcess, RuntimeProcessId};
pub use pty::{PtySession, PtySpec};
pub use reconcile::{PersistedRuntimeIdentity, RuntimeReconcileOutcome};
pub use termination::ensure_process_terminated;

#[cfg(test)]
mod tests;

mod auth_file;
pub use auth_file::{
    HarnessAuthFile, auth_file_digest, prepare_auth_files, read_refreshed_auth_file,
};

mod bedrock;
pub use bedrock::BedrockCredential;
