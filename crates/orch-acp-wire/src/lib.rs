//! ACP v1 messages exchanged with a stdio agent.
mod configuration;
mod mcp;
mod message;
mod permissions;
pub use configuration::{Capabilities, ModelSelector, SessionRestoration};
pub use mcp::{AcpEnvEntry, AcpHeaderEntry, AcpMcpServer};
pub use message::{Frame, Id, WireError, identifier};
pub use permissions::Permission;
