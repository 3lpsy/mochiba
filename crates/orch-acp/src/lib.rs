//! Generic ACP v1 stdio harness driver for operator-registered CLI agents.

mod config;
mod driver;
mod handshake;
mod session;
#[cfg(test)]
mod tests;
mod transport;
mod updates;
mod usage;

pub use config::{AcpAgentSpec, AcpDriverConfig};
pub use driver::AcpDriver;
