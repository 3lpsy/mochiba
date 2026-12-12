//! Stable harness driver boundary and normalized session model.

mod context;
mod driver;
mod error;
mod launch_spec;
mod probe;
mod provider;
mod registry;
mod session;

pub use context::{
    DriverLaunchContext, ExternalMcpInjection, McpBridgeInjection, McpBridgeTransport,
};
pub use driver::HarnessDriver;
pub use error::DriverError;
pub use probe::{ProbeReport, ProbeRequest};
pub use registry::DriverRegistry;
pub use session::HarnessSession;

#[cfg(test)]
mod tests;
