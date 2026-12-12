//! Podman execution using the shared container process implementation.

mod backend;

pub use backend::PodmanBackend;
pub use orch_docker::{ContainerIdentityMapping, DockerBackendConfig as PodmanBackendConfig};

#[cfg(all(test, unix))]
mod tests;
