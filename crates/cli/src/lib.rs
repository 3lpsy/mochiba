//! Typed command surface shared by the Gatehouse server and orchestrator.
mod api;
mod bwrap;
mod command;
mod config;
mod control;
mod dev;
mod mcp;
mod orchestrator;
mod selection;
mod server;

pub use api::{ApiArgs, ApiCommand, ApiLoginArgs, ApiRequestArgs, BootstrapArgs};
pub use bwrap::BwrapNetBridgeArgs;
pub use command::{Cli, Command, ServerCommand};
pub use config::ConfigArgs;
pub use control::{DaemonArgs, EnrollArgs};
pub use dev::{DevArgs, WorkerArgs};
pub use mcp::McpBridgeArgs;
pub use orchestrator::{
    CliApprovalPolicy, CliNetwork, IdentityArgs, OrchestratorArgs, OrchestratorCommand, ProbeArgs,
    RunArgs,
};
pub use selection::{
    BackendSelection, ContainerIdentityMapping, DockerNetwork, FirecrackerBootMode,
    KubernetesDnsPolicy, LibvirtImageSource, LibvirtSupervisorTransport, PlacementSelection,
};
pub use server::{ServerArgs, VoiceServerArgs};

#[cfg(test)]
mod tests;
