//! Authorized orchestrator session lifecycle and normalized event ordering.

mod backend_registry;
mod error;
mod manager;
mod paths;
mod policy;
mod receipt;
mod session;
mod session_types;
mod supervision;

pub use backend_registry::BackendRegistry;
pub use error::CoreError;
pub use manager::{
    AgentToolsActivator, AgentToolsProvider, AgentToolsSessionService, CommandOutcome,
    SessionAttachmentChunk, SessionAttachmentSource, SessionCredentials, SessionEgressRuntime,
    SessionExternalMcp, SessionManager, SessionNetwork, SessionProxy, SessionRemoteAssets,
    SessionServices, StartOutcome,
};
pub use policy::{OrchestratorPolicy, PolicyBuilder};
pub use supervision::{
    ActiveSessionPhase, PersistedActiveSession, PersistedRuntimeRecord, PersistedStartReceipt,
    ReconciledRuntime, ReconciledSession, ReconciliationReport, RetentionPolicy, SupervisionConfig,
    SupervisionStorage,
};

#[cfg(test)]
mod tests;
