use crate::{ApiArgs, BwrapNetBridgeArgs, DevArgs, McpBridgeArgs, OrchestratorArgs, ServerArgs};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "gatehouse",
    version,
    about = "Gatehouse server, orchestrator, and API client"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Generate a `UUIDv7` identifier for a new API resource.
    NewId,
    /// Run the Gatehouse API server.
    Server {
        #[command(subcommand)]
        command: ServerCommand,
    },
    /// Enroll, run, inspect, or probe an orchestrator.
    #[command(visible_alias = "orch")]
    Orchestrator(Box<OrchestratorArgs>),
    /// Authenticate and call Gatehouse over HTTP or HTTPS.
    Api(Box<ApiArgs>),
    /// Run the session-scoped stdio MCP bridge for authorized agent tools.
    McpBridge(McpBridgeArgs),
    /// Internal in-sandbox UDS network bridge for rootless bubblewrap sessions.
    #[command(hide = true)]
    BwrapNetBridge(BwrapNetBridgeArgs),
}

#[derive(Subcommand)]
pub enum ServerCommand {
    /// Start the production API server.
    Run(Box<ServerArgs>),
    /// Start local development with an initial administrator and profile.
    Dev(Box<DevArgs>),
}
