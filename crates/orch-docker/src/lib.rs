//! Hardened Docker container execution backend.

mod backend;
mod command;
mod config;
mod env_file;
mod process;
mod pty;
mod runner;

pub use backend::DockerBackend;
pub use config::{ContainerIdentityMapping, DockerBackendConfig};
pub use orch_network::NetworkEnforcer;
pub use pty::{PtyLauncher, SystemPtyLauncher};
pub use runner::{CommandOutput, ContainerCommandRunner, SystemContainerCommandRunner};

#[cfg(test)]
mod tests;
