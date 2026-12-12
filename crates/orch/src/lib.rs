//! Orchestrator composition root, reusable by standalone and unified binaries.

mod backend_builder;
mod builder;
mod bwrap_builder;
mod error;
mod firecracker_builder;
mod runtime_report;
mod standalone;

pub use backend_builder::{build_and_verify_execution_backend, build_execution_backend};
pub use builder::{
    build_driver_registry, build_session_manager, build_session_manager_with_backend,
};
pub use error::OrchestratorError;
pub use runtime_report::build_runtime_report;
pub use standalone::{build_control_network_config, run_standalone};
