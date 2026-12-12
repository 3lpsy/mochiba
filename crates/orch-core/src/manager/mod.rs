mod attachments;
mod auth_refresh;
pub use attachments::{SessionAttachmentChunk, SessionAttachmentSource};
mod control;
pub(crate) use auth_refresh::AuthRefreshState;
pub(crate) mod egress_secrets;
mod events;
pub(crate) mod external_mcp;
mod external_mcp_network;
pub(crate) mod external_mcp_policy;
mod filesystem;
mod home;
pub(crate) mod mcp_bridge;
mod mcp_bridge_helpers;
mod reserve;
mod services;
mod services_network;
mod start;
pub use services::{
    AgentToolsActivator, AgentToolsProvider, AgentToolsSessionService, SessionCredentials,
    SessionEgressRuntime, SessionExternalMcp, SessionNetwork, SessionProxy, SessionRemoteAssets,
    SessionServices,
};
mod state;
pub(crate) mod supervise;
mod usage;

pub use state::{CommandOutcome, SessionManager, StartOutcome};

pub(crate) use filesystem::PreparedFilesystem;

mod terminal;
mod terminal_types;
pub(crate) use terminal::{ManagedTerminal, TerminalContext};

mod editor;

mod tunnel;

mod lifecycle;

pub(crate) mod active_event;
mod workspace;
mod workspace_support;

#[cfg(target_os = "linux")]
mod workspace_git;
#[cfg(target_os = "linux")]
mod workspace_identity;

mod checkpoints;
mod git_operations;
