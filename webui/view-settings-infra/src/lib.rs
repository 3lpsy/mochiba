#![allow(non_snake_case)]

mod enrollment;
mod git_connections;
mod machines;
mod mcp_servers;
mod networking;
mod runtimes;
mod worker_launch;
mod worker_leases;
mod workspaces;

#[cfg(test)]
mod tests;

pub use git_connections::{CloneDialog, GitConnections};
pub use machines::Machines;
pub use mcp_servers::{McpServers, ProfileMcpServers};
pub use networking::{NetworkBindings, Networking};
pub use runtimes::Runtimes;
pub use worker_launch::WorkerLaunch;
pub use workspaces::{NewWorktree, Workspaces};

pub const WORKSPACES_STYLE: &str = include_str!("workspaces/style.css");
pub const NETWORKING_STYLE: &str = include_str!("networking/style.css");
pub const MCP_SERVERS_STYLE: &str = include_str!("mcp_servers/style.css");
pub const GIT_CONNECTIONS_STYLE: &str = include_str!("git_connections/style.css");
